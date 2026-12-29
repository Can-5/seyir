//! A game on a hidden screen, shut in a sandbox and frozen whenever Claude is not playing.

use crate::screen::{self, Camera, Screen};
use anyhow::{Context, Result, bail, ensure};
use image::RgbImage;
use schemars::JsonSchema;
use serde::Deserialize;
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::fs;
use std::os::unix::{fs::FileExt, process::CommandExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

const LONGEST_PLAY: u64 = 60_000;
const TICK: Duration = Duration::from_millis(5);

#[derive(Deserialize, JsonSchema, Default)]
pub struct Start {
    /// The program and its arguments, e.g. ["godot", "--path", "."], or one address: an http(s) URL or the path of an .html file.
    pub command: Vec<String>,
    /// The game's folder, as an absolute path. The game sees it and may write to it, but its changes are thrown away at the end. Leave out for a URL.
    #[serde(default)]
    pub folder: Option<PathBuf>,
    /// Further files or folders under the home folder that the game needs to read, as absolute paths. The rest of the home folder is hidden from it.
    #[serde(default)]
    pub readable: Vec<PathBuf>,
    /// Lets a program use the network. Off by default; a URL always has it.
    #[serde(default)]
    pub network: bool,
    /// Screen width, 320 to 3840. Default 1280.
    #[serde(default)]
    pub width: Option<u32>,
    /// Screen height, 240 to 2160. Default 720.
    #[serde(default)]
    pub height: Option<u32>,
    /// Seconds the game runs after its window appears, before it is frozen. Default 3, at most 60.
    #[serde(default)]
    pub settle: Option<f64>,
    /// Keyboard layout, e.g. "tr" to type Turkish letters. Default "us".
    #[serde(default)]
    pub layout: Option<String>,
}

#[derive(Deserialize, JsonSchema, Default, Clone)]
#[serde(deny_unknown_fields)]
pub struct Step {
    /// How long this step lasts, in milliseconds of game time.
    pub ms: u64,
    /// Keys held during the step: a letter or digit, or space, enter, escape, tab, shift, ctrl, alt, left, right, up, down, F1 to F12.
    #[serde(default)]
    pub keys: Vec<String>,
    /// Mouse buttons held during the step: left, middle, right.
    #[serde(default)]
    pub buttons: Vec<String>,
    /// Puts the pointer at [x, y] in screen pixels when the step begins, before any button goes down.
    #[serde(default)]
    pub point: Option<[i16; 2]>,
    /// Moves the pointer by [dx, dy] over the whole step. Use it to look around when the game holds the pointer.
    #[serde(default)]
    pub look: Option<[i32; 2]>,
    /// Wheel notches when the step begins; positive scrolls down.
    #[serde(default)]
    pub scroll: i32,
    /// Text typed when the step begins.
    #[serde(default)]
    pub text: String,
}

pub struct Game {
    stage: Child,
    unit: String,
    dir: tempfile::TempDir,
    camera: Camera,
    screen: Screen,
    clock: fs::File,
    frozen_since: Option<Instant>,
    frozen: Duration,
    /// Time the game itself has lived through.
    played: Duration,
}

pub struct Played {
    pub frames: Vec<(String, RgbImage)>,
    pub clock: f64,
    pub ended: bool,
}

fn home() -> Result<PathBuf> {
    Ok(PathBuf::from(std::env::var_os("HOME").context("HOME is not set")?).canonicalize()?)
}

fn on_path(program: &str) -> Option<PathBuf> {
    if program.contains('/') {
        return Some(PathBuf::from(program));
    }
    std::env::split_paths(&std::env::var_os("PATH")?).map(|d| d.join(program)).find(|p| p.is_file())
}

/// Finds a Chromium: one from the system, or the newest that Playwright brought.
fn browser() -> Result<PathBuf> {
    if let Some(p) = std::env::var_os("SEYIR_BROWSER") {
        return Ok(p.into());
    }
    for name in ["chromium", "chromium-browser", "google-chrome", "google-chrome-stable"] {
        if let Some(p) = on_path(name) {
            return Ok(p);
        }
    }
    let mut found: Vec<(u32, PathBuf)> = fs::read_dir(home()?.join(".cache/ms-playwright"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let n = e.file_name().to_str()?.strip_prefix("chromium-")?.parse().ok()?;
            let p = ["chrome-linux64/chrome", "chrome-linux/chrome"]
                .map(|c| e.path().join(c))
                .into_iter()
                .find(|p| p.is_file())?;
            Some((n, p))
        })
        .collect();
    found.sort();
    found.pop().map(|f| f.1).context("no Chromium found; install one or set SEYIR_BROWSER")
}

fn library() -> Option<PathBuf> {
    let here = std::env::current_exe().ok()?.canonicalize().ok()?;
    let dir = here.parent()?;
    ["libseyir_clock.so", "../lib/seyir/libseyir_clock.so"]
        .map(|p| dir.join(p))
        .into_iter()
        .find_map(|p| p.canonicalize().ok())
}

/// What goes on the command line of `bwrap`.
struct Sandbox {
    args: Vec<OsString>,
    home: PathBuf,
    shown: BTreeSet<PathBuf>,
}

impl Sandbox {
    fn new(home: PathBuf) -> Self {
        Self { args: Vec::new(), home, shown: BTreeSet::new() }
    }

    fn add<const N: usize>(&mut self, args: [&dyn AsRef<std::ffi::OsStr>; N]) {
        self.args.extend(args.iter().map(|a| a.as_ref().to_owned()));
    }

    /// Refuses a folder that would bring the whole home folder back into view.
    fn check(&self, path: &Path) -> Result<PathBuf> {
        ensure!(path.is_absolute(), "{} is not an absolute path", path.display());
        let real = path.canonicalize().with_context(|| format!("{} not found", path.display()))?;
        ensure!(
            !self.home.starts_with(&real),
            "{} holds the whole home folder; name the game's own folder",
            real.display()
        );
        Ok(real)
    }

    fn show(&mut self, path: &Path) -> Result<()> {
        let real = self.check(path)?;
        for p in [real, path.to_path_buf()] {
            if self.shown.insert(p.clone()) {
                self.add([&"--ro-bind", &p, &p]);
            }
        }
        Ok(())
    }
}

fn sandbox(s: &Start, dir: &Path, display: &str) -> Result<Vec<OsString>> {
    let home = home()?;
    let runtime = format!("/run/user/{}", unsafe { libc::getuid() });
    let mut b = Sandbox::new(home.clone());
    b.add([&"--die-with-parent", &"--new-session", &"--unshare-pid", &"--unshare-ipc"]);
    b.add([&"--unshare-uts", &"--clearenv", &"--ro-bind", &"/", &"/", &"--dev", &"/dev"]);
    for d in ["/dev/dri", "/dev/nvidia0", "/dev/nvidiactl", "/dev/nvidia-modeset", "/dev/nvidia-uvm"] {
        b.add([&"--dev-bind-try", &d, &d]);
    }
    b.add([&"--proc", &"/proc", &"--tmpfs", &"/tmp", &"--tmpfs", &"/dev/shm"]);
    b.add([&"--ro-bind", &"/tmp/.X11-unix", &"/tmp/.X11-unix"]);
    b.add([&"--tmpfs", &"/run/user", &"--perms", &"0700", &"--dir", &runtime]);
    // Other people's files and plugged-in disks are none of the game's business.
    for d in ["/home", "/root", "/mnt", "/media", "/run/media", "/var/home"] {
        if Path::new(d).is_dir() && !Path::new(d).is_symlink() {
            b.add([&"--tmpfs", &d]);
        }
    }
    b.add([&"--bind", &dir.join("home"), &home]);

    let first = s.command.first().context("the command is empty")?;
    let web = first.starts_with("http://") || first.starts_with("https://");
    let page = !web && [".html", ".htm"].iter().any(|e| first.to_ascii_lowercase().ends_with(e));
    let mut folder = s.folder.clone();
    let program: Vec<OsString> = if web || page {
        ensure!(s.command.len() == 1, "an address stands alone, without arguments");
        let address = if web {
            first.clone()
        } else {
            let file = match &folder {
                Some(f) => f.join(first),
                None => PathBuf::from(first),
            };
            let file = file.canonicalize().with_context(|| format!("{first} not found"))?;
            if folder.is_none() {
                folder = file.parent().map(Path::to_path_buf);
            }
            format!("file://{}", escape(&file))
        };
        let chrome = browser()?.canonicalize()?;
        if chrome.starts_with(&home) {
            b.show(chrome.parent().context("odd browser path")?)?;
        }
        let mut c: Vec<OsString> = vec![chrome.into()];
        c.extend(
            [
                "--no-first-run",
                "--no-default-browser-check",
                "--disable-infobars",
                "--disable-sync",
                "--disable-background-networking",
                "--disable-component-update",
                "--disable-features=Translate,MediaRouter",
                "--password-store=basic",
                "--ozone-platform=x11",
                "--allow-file-access-from-files",
                "--autoplay-policy=no-user-gesture-required",
                "--window-position=0,0",
                "--start-fullscreen",
            ]
            .map(OsString::from),
        );
        c.push(format!("--user-data-dir={}", home.join("browser").display()).into());
        c.push(format!("--app={address}").into());
        c
    } else {
        let at = match (&folder, first.contains('/')) {
            (Some(f), true) => f.join(first),
            _ => on_path(first).with_context(|| format!("program \"{first}\" not found"))?,
        };
        let real = at.canonicalize().with_context(|| format!("program \"{first}\" not found"))?;
        if real.starts_with(&home) || at.starts_with(&home) {
            let inside = folder.as_ref().and_then(|f| f.canonicalize().ok());
            if inside.is_none_or(|f| !real.starts_with(f)) {
                b.show(&at)?;
            }
        }
        std::iter::once(at.into()).chain(s.command[1..].iter().map(OsString::from)).collect()
    };
    if let Some(f) = &folder {
        let f = b.check(f)?;
        // The game may write next to itself, into memory; the real folder stays as it is.
        b.add([&"--overlay-src", &f, &"--tmp-overlay", &f, &"--chdir", &f]);
    } else {
        b.add([&"--chdir", &home]);
    }
    for r in &s.readable {
        b.show(r)?;
    }
    if !web && !s.network {
        b.add([&"--unshare-net"]);
    }
    let path = std::env::var_os("PATH").unwrap_or_else(|| "/usr/bin:/bin".into());
    b.add([&"--setenv", &"PATH", &path, &"--setenv", &"HOME", &home]);
    b.add([&"--setenv", &"XDG_RUNTIME_DIR", &runtime, &"--setenv", &"DISPLAY", &display]);
    b.add([&"--setenv", &"XDG_SESSION_TYPE", &"x11", &"--setenv", &"SDL_VIDEODRIVER", &"x11"]);
    let language = std::env::var_os("LANG").unwrap_or_else(|| "C.UTF-8".into());
    b.add([&"--setenv", &"LANG", &language]);
    if let Some(l) = library() {
        // Its own place, so that nothing else of the home folder comes along.
        let (lib, clock) = ("/tmp/seyir/clock.so", "/tmp/seyir/clock");
        b.add([&"--ro-bind", &l, &lib, &"--ro-bind", &dir.join("clock"), &clock]);
        b.add([&"--setenv", &"LD_PRELOAD", &lib, &"--setenv", &"SEYIR_CLOCK", &clock]);
    }
    b.add([&"--"]);
    b.args.extend(program);
    Ok(b.args)
}

fn escape(p: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let mut s = String::new();
    for c in p.as_os_str().as_bytes() {
        if c.is_ascii_alphanumeric() || b"/-_.~".contains(c) {
            s.push(*c as char);
        } else {
            s.push_str(&format!("%{c:02X}"));
        }
    }
    s
}

fn scope(unit: &str) -> Vec<OsString> {
    ["systemd-run", "--user", "--scope", "--quiet", "--collect", "-p", "RuntimeMaxSec=6h"]
        .into_iter()
        .chain(["-p", "MemoryMax=75%", "-p", "TasksMax=4096", "-u", unit, "--"])
        .map(OsString::from)
        .collect()
}

impl Game {
    /// Must run on a thread that lives as long as the game: the screen dies with that thread.
    pub fn start(s: &Start) -> Result<Self> {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let (w, h) = (s.width.unwrap_or(1280), s.height.unwrap_or(720));
        ensure!((320..=3840).contains(&w) && (240..=2160).contains(&h), "odd screen size {w}x{h}");
        let settle = s.settle.unwrap_or(3.);
        ensure!((0. ..=60.).contains(&settle), "settle must lie between 0 and 60");
        let layout = s.layout.as_deref().unwrap_or("us");
        let plain = layout.chars().all(|c| c.is_ascii_lowercase());
        ensure!(plain && (2..=8).contains(&layout.len()), "odd keyboard layout \"{layout}\"");
        for tool in ["gamescope", "gamescopectl", "bwrap", "systemd-run"] {
            on_path(tool).with_context(|| format!("{tool} is not installed"))?;
        }
        let dir = tempfile::Builder::new().prefix(&format!("seyir-{}-", std::process::id())).tempdir()?;
        sweep();
        fs::create_dir(dir.path().join("home"))?;
        fs::write(dir.path().join("clock"), 0i64.to_ne_bytes())?;
        let clock = fs::OpenOptions::new().write(true).open(dir.path().join("clock"))?;
        let unit = format!("seyir-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));

        // Errors in the request should come out before anything is started.
        sandbox(s, dir.path(), ":0")?;

        // gamescope starts a small waiting program; the game follows once the screen is known.
        let log = fs::File::create(dir.path().join("log"))?;
        let mut stage = scope(&format!("{unit}-stage"));
        stage.extend(["gamescope", "--backend", "headless", "-r", "60"].map(OsString::from));
        for (flag, n) in [("-W", w), ("-H", h), ("-w", w), ("-h", h)] {
            stage.extend([flag.into(), n.to_string().into()]);
        }
        stage.extend(["--", "sh", "-c"].map(OsString::from));
        stage.push(r#"echo "$DISPLAY $GAMESCOPE_WAYLAND_DISPLAY" > "$0/display.new" && mv "$0/display.new" "$0/display"; while [ ! -e "$0/go" ]; do sleep 0.05; done; exec sh "$0/go""#.into());
        stage.push(dir.path().into());
        let mut c = Command::new(&stage[0]);
        c.args(&stage[1..])
            .env("ENABLE_GAMESCOPE_WSI", "0")
            .env("XKB_DEFAULT_LAYOUT", layout)
            .env_remove("LD_PRELOAD")
            .stdin(Stdio::null())
            .stdout(log.try_clone()?)
            .stderr(log);
        unsafe {
            c.pre_exec(|| {
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
                Ok(())
            });
        }
        let mut stage = Kill(Some(c.spawn().context("could not start the hidden screen")?), unit.clone());

        let display = wait(Duration::from_secs(15), || {
            if stage.0.as_mut().unwrap().try_wait()?.is_some() {
                bail!("the hidden screen ended at once:\n{}", tail(dir.path()));
            }
            Ok(fs::read_to_string(dir.path().join("display")).ok().map(|d| d.trim().to_owned()))
        })?
        .context("the hidden screen did not come up")?;
        let (display, socket) = display.split_once(' ').context("the hidden screen has no name")?;
        let camera = Camera::new(socket.to_owned(), dir.path().to_path_buf());

        let mut game = scope(&format!("{unit}-game"));
        game.push("env".into());
        game.push("ENABLE_GAMESCOPE_WSI=0".into());
        game.push("bwrap".into());
        game.extend(sandbox(s, dir.path(), display)?);
        let line: Vec<_> = game.iter().map(|a| quote(a)).collect::<Result<_>>()?;
        fs::write(dir.path().join("go.new"), format!("exec {}\n", line.join(" ")))?;
        fs::rename(dir.path().join("go.new"), dir.path().join("go"))?;

        let started = Instant::now();
        let shown = wait(Duration::from_secs(45), || {
            if stage.0.as_mut().unwrap().try_wait()?.is_some() {
                bail!("the game ended before it showed anything:\n{}", tail(dir.path()));
            }
            Ok(camera.picture()?.filter(|p| p.pixels().any(|p| p.0 != [0; 3])).map(drop))
        })?;
        if shown.is_none() {
            bail!("the game showed nothing for 45 seconds:\n{}", tail(dir.path()));
        }
        let screen = Screen::open(display)?;
        let mut g = Self {
            stage: stage.0.take().unwrap(),
            unit,
            dir,
            camera,
            screen,
            clock,
            frozen_since: None,
            frozen: Duration::ZERO,
            played: Duration::ZERO,
        };
        std::thread::sleep(Duration::from_secs_f64(settle));
        g.freeze(true)?;
        g.played = started.elapsed();
        Ok(g)
    }

    fn control(&self) -> Result<PathBuf> {
        let me = fs::read_to_string("/proc/self/cgroup")?;
        let own = me.lines().find_map(|l| l.strip_prefix("0::")).context("cgroup v2 is needed")?;
        // Everything of a user sits under user@UID.service; scopes go to app.slice there.
        let manager = format!("user@{}.service", unsafe { libc::getuid() });
        let root = match own.split_once(&manager) {
            Some((before, _)) => format!("{before}{manager}"),
            None => format!("/user.slice/user-{}.slice/{manager}", unsafe { libc::getuid() }),
        };
        let p = PathBuf::from(format!("/sys/fs/cgroup{root}/app.slice/{}-game.scope", self.unit));
        ensure!(p.is_dir(), "the game has ended:\n{}", tail(self.dir.path()));
        Ok(p)
    }

    fn freeze(&mut self, on: bool) -> Result<()> {
        if on == self.frozen_since.is_some() {
            return Ok(());
        }
        let c = self.control()?;
        if let Some(since) = self.frozen_since {
            self.frozen += since.elapsed();
            self.clock.write_all_at(&(self.frozen.as_nanos() as i64).to_ne_bytes(), 0)?;
            fs::write(c.join("cgroup.freeze"), "0")?;
            self.frozen_since = None;
        } else {
            fs::write(c.join("cgroup.freeze"), "1")?;
            let done = wait(Duration::from_secs(3), || {
                let e = fs::read_to_string(c.join("cgroup.events"))?;
                Ok(e.contains("frozen 1").then_some(()))
            })?;
            self.frozen_since = Some(Instant::now());
            ensure!(done.is_some(), "the game could not be frozen");
        }
        Ok(())
    }

    pub fn ended(&mut self) -> bool {
        !matches!(self.stage.try_wait(), Ok(None)) || self.control().is_err()
    }

    pub fn log(&self) -> String {
        tail(self.dir.path())
    }

    pub fn clock(&self) -> f64 {
        self.played.as_secs_f64()
    }

    pub fn picture(&self) -> Result<RgbImage> {
        self.camera.picture()?.context("the hidden screen shows nothing")
    }

    /// Lets the game run through the steps, takes pictures on the way and freezes it again.
    pub fn play(&mut self, steps: &[Step], pictures: usize) -> Result<Played> {
        let total = self.check(steps)?;
        let n = pictures.clamp(1, 16);
        // The last picture is taken at the very end; the others are spread before it.
        let times: Vec<u64> = (1..=n as u64).map(|i| total * i / n as u64).collect();
        self.freeze(false)?;
        // A thawed game loses the first key that is held for another one.
        if steps.iter().any(|s| !s.text.is_empty() || s.keys.iter().any(|k| modifier(&k.to_lowercase()))) {
            let began = Instant::now();
            self.screen.wake()?;
            self.played += began.elapsed();
        }
        let began = Instant::now();
        let from = self.played.as_secs_f64();
        let camera = &self.camera;
        let (done, frames) = std::thread::scope(|scope| {
            let shots = scope.spawn(|| {
                let mut out = Vec::new();
                for t in &times[..n - 1] {
                    let at = Duration::from_millis(*t);
                    std::thread::sleep(at.saturating_sub(began.elapsed()));
                    let now = began.elapsed().as_secs_f64();
                    if let Ok(Some(p)) = camera.picture() {
                        out.push((format!("{:.1}s", from + now), p));
                    }
                }
                out
            });
            let done = self.act(steps, began);
            (done, shots.join().unwrap_or_default())
        });
        let ended = self.ended();
        if !ended {
            // Two pictures of the game, so that it sees the keys go up.
            std::thread::sleep(Duration::from_millis(34));
            self.freeze(true)?;
        }
        self.played += began.elapsed();
        done?;
        let mut frames = frames;
        if !ended {
            frames.push((format!("{:.1}s", self.clock()), self.picture()?));
        }
        Ok(Played { frames, clock: self.clock(), ended })
    }

    fn check(&self, steps: &[Step]) -> Result<u64> {
        ensure!(!steps.is_empty(), "no steps");
        ensure!(steps.len() <= 200, "at most 200 steps at once");
        let total = steps.iter().try_fold(0u64, |a, s| a.checked_add(s.ms)).unwrap_or(u64::MAX);
        ensure!((1..=LONGEST_PLAY).contains(&total), "steps must last 1 to {LONGEST_PLAY} ms together");
        let (w, h) = self.screen.size();
        for s in steps {
            for k in &s.keys {
                ensure!(self.screen.knows(k), "unknown key \"{k}\"");
            }
            for b in &s.buttons {
                ensure!(screen::button(b).is_some(), "unknown button \"{b}\"");
            }
            if let Some([x, y]) = s.point {
                let inside = x >= 0 && y >= 0 && (x as u16) < w && (y as u16) < h;
                ensure!(inside, "[{x}, {y}] lies outside the {w}x{h} screen");
            }
            ensure!(s.scroll.abs() <= 100, "at most 100 notches at once");
            ensure!(s.text.chars().count() <= 1000, "at most 1000 letters at once");
            if let Some(c) = s.text.chars().find(|c| !self.screen.writes(*c)) {
                bail!("the keyboard layout has no '{c}'; start the game with another layout");
            }
        }
        Ok(total)
    }

    fn act(&self, steps: &[Step], began: Instant) -> Result<()> {
        let (mut keys, mut buttons) = (BTreeSet::new(), BTreeSet::new());
        let mut end = Duration::ZERO;
        let result = (|| {
            for s in steps {
                let start = end;
                end += Duration::from_millis(s.ms);
                // A key that the next step holds too stays down in between.
                let want: BTreeSet<String> = s.keys.iter().map(|k| k.to_lowercase()).collect();
                for k in keys.difference(&want) {
                    self.screen.key(k, false)?;
                }
                let press: BTreeSet<u8> = s.buttons.iter().filter_map(|b| screen::button(b)).collect();
                for b in buttons.difference(&press) {
                    self.screen.button(*b, false)?;
                }
                if let Some([x, y]) = s.point {
                    self.screen.point(x, y)?;
                }
                for k in press_order(want.difference(&keys)) {
                    self.screen.key(k, true)?;
                }
                for b in press.difference(&buttons) {
                    self.screen.button(*b, true)?;
                }
                (keys, buttons) = (want, press);
                for _ in 0..s.scroll.abs() {
                    let b = if s.scroll > 0 { 5 } else { 4 };
                    self.screen.button(b, true)?;
                    self.screen.button(b, false)?;
                }
                if !s.text.is_empty() {
                    self.screen.write(&s.text)?;
                }
                let mut gone = [0i32; 2];
                while began.elapsed() < end {
                    if let Some(look) = s.look {
                        let part = (began.elapsed().saturating_sub(start)).as_secs_f64()
                            / (end - start).as_secs_f64();
                        gone = self.look(look, gone, part.min(1.))?;
                    }
                    std::thread::sleep(TICK.min(end.saturating_sub(began.elapsed())));
                }
                if let Some(look) = s.look {
                    self.look(look, gone, 1.)?;
                }
            }
            Ok(())
        })();
        // Whatever happened, nothing may stay pressed.
        for k in &keys {
            let _ = self.screen.key(k, false);
        }
        for b in &buttons {
            let _ = self.screen.button(*b, false);
        }
        result
    }

    fn look(&self, whole: [i32; 2], gone: [i32; 2], part: f64) -> Result<[i32; 2]> {
        let to = whole.map(|n| (n as f64 * part).round() as i32);
        let step = [to[0] - gone[0], to[1] - gone[1]].map(|n| n.clamp(-30_000, 30_000) as i16);
        if step != [0, 0] {
            self.screen.nudge(step[0], step[1])?;
        }
        Ok(to)
    }
}

fn modifier(key: &str) -> bool {
    matches!(key, "ctrl" | "shift" | "alt")
}

/// Ctrl, shift and alt first: "ctrl" and "a" of one step mean Ctrl+A, not an "a" and then Ctrl.
fn press_order<'a>(keys: impl Iterator<Item = &'a String>) -> Vec<&'a String> {
    let mut all: Vec<&String> = keys.collect();
    all.sort_by_key(|k| !modifier(k));
    all
}

fn wait<T>(most: Duration, mut ready: impl FnMut() -> Result<Option<T>>) -> Result<Option<T>> {
    let began = Instant::now();
    loop {
        if let Some(t) = ready()? {
            return Ok(Some(t));
        }
        if began.elapsed() > most {
            return Ok(None);
        }
        std::thread::sleep(Duration::from_millis(30));
    }
}

fn quote(a: &std::ffi::OsStr) -> Result<String> {
    let a = a.to_str().context("a path that is not UTF-8")?;
    Ok(format!("'{}'", a.replace('\'', r"'\''")))
}

/// The last lines of what the game and the screen wrote, without gamescope's own chatter.
fn tail(dir: &Path) -> String {
    let all = fs::read(dir.join("log")).unwrap_or_default();
    let all = String::from_utf8_lossy(&all);
    let lines: Vec<&str> = all
        .lines()
        .filter(|l| !l.contains("[gamescope]") && !l.starts_with('>') && !l.contains("xkbcomp"))
        .filter(|l| !l.contains("X server") && !l.trim().is_empty())
        .collect();
    let from = lines.len().saturating_sub(25);
    lines[from..].iter().map(|l| l.chars().take(300).collect::<String>() + "\n").collect()
}

/// Removes folders of servers that were killed and could not tidy up.
fn sweep() {
    use std::os::unix::fs::MetadataExt;
    for e in fs::read_dir(std::env::temp_dir()).into_iter().flatten().flatten() {
        let name = e.file_name();
        let pid =
            name.to_str().and_then(|n| n.strip_prefix("seyir-")?.split_once('-')?.0.parse::<u32>().ok());
        let mine = e.metadata().is_ok_and(|m| m.is_dir() && m.uid() == unsafe { libc::getuid() });
        if pid.is_some_and(|p| !Path::new(&format!("/proc/{p}")).exists()) && mine {
            let _ = fs::remove_dir_all(e.path());
        }
    }
}

/// Ends both scopes even when starting fails half-way.
struct Kill(Option<Child>, String);

impl Drop for Kill {
    fn drop(&mut self) {
        if let Some(mut c) = self.0.take() {
            end(&mut c, &self.1);
        }
    }
}

fn end(stage: &mut Child, unit: &str) {
    // A frozen game takes this signal too.
    let _ = Command::new("systemctl")
        .args(["--user", "kill", "--signal=SIGKILL"])
        .args([format!("{unit}-game.scope"), format!("{unit}-stage.scope")])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    let _ = stage.kill();
    let _ = stage.wait();
}

impl Drop for Game {
    fn drop(&mut self) {
        end(&mut self.stage, &self.unit);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(s: &Start) -> Result<String> {
        let dir = tempfile::tempdir()?;
        Ok(sandbox(s, dir.path(), ":9")?.join(" ".as_ref()).into_string().unwrap())
    }

    #[test]
    fn shortcuts_begin_with_ctrl() {
        let keys: BTreeSet<String> = ["a", "ctrl", "shift", "alt", "z"].map(String::from).into();
        assert_eq!(press_order(keys.iter()), ["alt", "ctrl", "shift", "a", "z"]);
    }

    #[test]
    fn the_home_folder_cannot_be_the_game_folder() {
        for f in [home().unwrap(), "/".into(), "/home".into(), home().unwrap().join(".")] {
            let s = Start { command: vec!["true".into()], folder: Some(f.clone()), ..Default::default() };
            assert!(args(&s).is_err(), "{}", f.display());
            let s = Start { command: vec!["true".into()], readable: vec![f], ..Default::default() };
            assert!(args(&s).is_err());
        }
    }

    #[test]
    fn network_only_when_asked() {
        let mut s = Start { command: vec!["true".into()], ..Default::default() };
        assert!(args(&s).unwrap().contains("--unshare-net"));
        s.network = true;
        assert!(!args(&s).unwrap().contains("--unshare-net"));
    }

    #[test]
    fn quotes_survive_the_shell() {
        let nasty = "a'b $(id) `x` \"\\ \n;";
        let out = Command::new("sh")
            .args(["-c", &format!("printf %s {}", quote(nasty.as_ref()).unwrap())])
            .output()
            .unwrap();
        assert_eq!(out.stdout, nasty.as_bytes());
    }

    #[test]
    fn addresses_are_escaped() {
        assert_eq!(escape(Path::new("/a b/ü#.html")), "/a%20b/%C3%BC%23.html");
    }
}
