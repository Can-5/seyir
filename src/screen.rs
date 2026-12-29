//! The hidden screen: takes pictures of it and sends keys and pointer movements to it.

use anyhow::{Context, Result, bail};
use image::RgbImage;
use std::collections::HashMap;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};
use x11rb::connection::Connection;
use x11rb::protocol::xproto::ConnectionExt as _;
use x11rb::protocol::xtest::ConnectionExt as _;
use x11rb::rust_connection::RustConnection;

const KEY_DOWN: u8 = 2;
const KEY_UP: u8 = 3;
const BUTTON_DOWN: u8 = 4;
const BUTTON_UP: u8 = 5;
const MOTION: u8 = 6;
const SHIFT: u32 = 0xffe1;
const ALT_GR: u32 = 0xfe03;

pub struct Screen {
    x: RustConnection,
    root: u32,
    width: u16,
    height: u16,
    /// Key symbol to key code, and the key to hold with it, if any.
    keys: HashMap<u32, (u8, Option<u32>)>,
}

/// The layout only arrives with the first key. Shift does nothing by itself.
fn wake(x: &impl Connection, root: u32) -> Result<()> {
    for kind in [KEY_DOWN, KEY_UP] {
        x.xtest_fake_input(kind, 50, 0, root, 0, 0, 0)?.check()?;
        std::thread::sleep(Duration::from_millis(80));
    }
    Ok(())
}

impl Screen {
    pub fn open(display: &str) -> Result<Self> {
        let (x, n) = x11rb::connect(Some(display)).context("the hidden screen does not answer")?;
        let s = &x.setup().roots[n];
        let (root, width, height) = (s.root, s.width_in_pixels, s.height_in_pixels);
        x.xtest_get_version(2, 2)?.reply().context("no XTEST on the hidden screen")?;
        wake(&x, root)?;
        let (min, max) = (x.setup().min_keycode, x.setup().max_keycode);
        let map = x.get_keyboard_mapping(min, max - min + 1)?.reply()?;
        let mut keys = HashMap::new();
        // Symbols 0 and 1 are the plain and shifted ones, 4 is the one with AltGr.
        for (level, held) in [(0, None), (1, Some(SHIFT)), (4, Some(ALT_GR))] {
            for (i, symbols) in map.keysyms.chunks(map.keysyms_per_keycode as usize).enumerate() {
                if let Some(symbol) = symbols.get(level).filter(|s| **s != 0) {
                    keys.entry(*symbol).or_insert((min + i as u8, held));
                }
            }
        }
        Ok(Self { x, root, width, height, keys })
    }

    /// Lets the window in front take note of the keyboard. Without it the first key held for a
    /// shortcut is lost: Ctrl+A types an "a".
    pub fn wake(&self) -> Result<()> {
        wake(&self.x, self.root)
    }

    pub fn size(&self) -> (u16, u16) {
        (self.width, self.height)
    }

    fn send(&self, kind: u8, detail: u8, x: i16, y: i16) -> Result<()> {
        self.x.xtest_fake_input(kind, detail, 0, self.root, x, y, 0)?.check()?;
        Ok(())
    }

    pub fn key(&self, name: &str, down: bool) -> Result<()> {
        let symbol = symbol(name).with_context(|| format!("unknown key \"{name}\""))?;
        let Some((code, _)) = self.keys.get(&symbol) else {
            bail!("the keyboard has no key \"{name}\"");
        };
        self.send(if down { KEY_DOWN } else { KEY_UP }, *code, 0, 0)
    }

    /// Whether `key` would accept this name.
    pub fn knows(&self, name: &str) -> bool {
        symbol(name).is_some_and(|s| self.keys.contains_key(&s))
    }

    /// Whether the keyboard layout has this letter.
    pub fn writes(&self, c: char) -> bool {
        self.letter(c).is_some()
    }

    fn letter(&self, c: char) -> Option<(u8, Option<u32>)> {
        match c {
            '\n' => self.keys.get(&0xff0d),
            '\t' => self.keys.get(&0xff09),
            c => old_name(c).and_then(|s| self.keys.get(&s)).or_else(|| self.keys.get(&of_char(c))),
        }
        .copied()
    }

    pub fn write(&self, text: &str) -> Result<()> {
        let pause = Duration::from_millis(12);
        for c in text.chars() {
            let (code, held) = self.letter(c).with_context(|| format!("no key writes '{c}'"))?;
            let held = held.and_then(|h| self.keys.get(&h)).map(|k| k.0);
            if let Some(h) = held {
                self.send(KEY_DOWN, h, 0, 0)?;
            }
            self.send(KEY_DOWN, code, 0, 0)?;
            std::thread::sleep(pause);
            self.send(KEY_UP, code, 0, 0)?;
            if let Some(h) = held {
                self.send(KEY_UP, h, 0, 0)?;
            }
            std::thread::sleep(pause);
        }
        Ok(())
    }

    pub fn point(&self, x: i16, y: i16) -> Result<()> {
        self.send(MOTION, 0, x, y)
    }

    /// Moves the pointer by a distance, as games that hold the pointer expect.
    pub fn nudge(&self, dx: i16, dy: i16) -> Result<()> {
        self.send(MOTION, 1, dx, dy)
    }

    pub fn button(&self, number: u8, down: bool) -> Result<()> {
        self.send(if down { BUTTON_DOWN } else { BUTTON_UP }, number, 0, 0)
    }
}

/// Takes pictures of what gamescope shows. Reading the windows over X11 gives old pictures, since
/// Xwayland hands the frames of a game on without copying them into the window.
pub struct Camera {
    socket: String,
    dir: PathBuf,
}

impl Camera {
    pub fn new(socket: String, dir: PathBuf) -> Self {
        Self { socket, dir }
    }

    /// `None` when the screen has nothing to show yet.
    pub fn picture(&self) -> Result<Option<RgbImage>> {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let file = self.dir.join(format!("{}.png", NEXT.fetch_add(1, Ordering::Relaxed)));
        let asked = Command::new("gamescopectl")
            .arg("screenshot")
            .arg(&file)
            .env("GAMESCOPE_WAYLAND_DISPLAY", &self.socket)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .context("gamescopectl is not installed")?;
        if !asked.success() {
            bail!("the hidden screen gave no picture");
        }
        let began = Instant::now();
        while began.elapsed() < Duration::from_secs(3) {
            // The file grows while it is written; only a whole one can be read.
            if let Ok(bytes) = std::fs::read(&file)
                && bytes.ends_with(b"IEND\xae\x42\x60\x82")
            {
                let _ = std::fs::remove_file(&file);
                return Ok(Some(image::load_from_memory(&bytes)?.into_rgb8()));
            }
            std::thread::sleep(Duration::from_millis(4));
        }
        Ok(None)
    }
}

pub fn button(name: &str) -> Option<u8> {
    Some(match name {
        "left" => 1,
        "middle" => 2,
        "right" => 3,
        _ => return None,
    })
}

/// Letters outside Latin-1 that keyboard layouts still list under their names from Latin-2 to -9.
fn old_name(c: char) -> Option<u32> {
    Some(match c {
        'ş' => 0x1ba,
        'Ş' => 0x1aa,
        'ğ' => 0x2bb,
        'Ğ' => 0x2ab,
        'ı' => 0x2b9,
        'İ' => 0x2a9,
        '€' => 0x20ac,
        _ => return None,
    })
}

fn of_char(c: char) -> u32 {
    match c as u32 {
        n @ (0x20..=0x7e | 0xa0..=0xff) => n,
        n => 0x0100_0000 + n,
    }
}

fn symbol(name: &str) -> Option<u32> {
    let mut letters = name.chars();
    if let (Some(c), None) = (letters.next(), letters.next()) {
        // A game asks for the key, not for the capital letter.
        return Some(of_char(c.to_ascii_lowercase()));
    }
    let n = name.to_ascii_lowercase();
    if let Some(f) = n.strip_prefix('f').and_then(|f| f.parse::<u32>().ok()) {
        return (1..=12).contains(&f).then_some(0xffbd + f);
    }
    Some(match n.trim_start_matches("arrow") {
        "space" => 0x20,
        "enter" | "return" => 0xff0d,
        "escape" | "esc" => 0xff1b,
        "tab" => 0xff09,
        "backspace" => 0xff08,
        "delete" => 0xffff,
        "insert" => 0xff63,
        "home" => 0xff50,
        "end" => 0xff57,
        "pageup" => 0xff55,
        "pagedown" => 0xff56,
        "left" => 0xff51,
        "up" => 0xff52,
        "right" => 0xff53,
        "down" => 0xff54,
        "shift" => 0xffe1,
        "ctrl" | "control" => 0xffe3,
        "alt" => 0xffe9,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_of_keys() {
        assert_eq!(symbol("W"), Some('w' as u32));
        assert_eq!(symbol("ArrowLeft"), Some(0xff51));
        assert_eq!(symbol("F12"), Some(0xffc9));
        assert_eq!(symbol("f"), Some('f' as u32));
        assert_eq!(symbol("F13"), None);
        assert_eq!(symbol(""), None);
        assert_eq!(symbol("jump"), None);
        assert_eq!(of_char('ş'), 0x0100_015f);
    }
}
