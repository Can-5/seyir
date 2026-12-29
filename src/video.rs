//! Watching a video: pictures at the moments that matter, together with what is said.

use crate::{sheet, speech};
use anyhow::{Context, Result, bail, ensure};
use image::RgbImage;
use schemars::JsonSchema;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const LONGEST_TEXT: usize = 14_000;

#[derive(Deserialize, JsonSchema)]
pub struct Watch {
    /// Absolute path of a video or audio file, or the http(s) address of a page with a video.
    pub source: String,
    /// First second to watch. Default: the beginning.
    #[serde(default)]
    pub from: Option<f64>,
    /// Last second to watch. Default: the end.
    #[serde(default)]
    pub to: Option<f64>,
    /// How many pictures, 1 to 36. Default 16. Fewer pictures are larger.
    #[serde(default)]
    pub pictures: Option<usize>,
    /// Whether to give what is said. Default true. Without subtitles, speech is recognised on this computer, which takes a while for long parts.
    #[serde(default)]
    pub words: Option<bool>,
    /// Language of the speech as a two-letter code. Default: recognised.
    #[serde(default)]
    pub language: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
pub struct Look {
    /// The same source as for video_watch.
    pub source: String,
    /// The second to look at.
    pub at: f64,
    /// Part of the picture as [left, top, width, height], each from 0 to 1. Use it to read small text.
    #[serde(default)]
    pub part: Option<[f64; 4]>,
}

pub struct Watched {
    pub text: String,
    pub sheet: Option<Vec<u8>>,
}

struct Video {
    file: PathBuf,
    title: String,
    length: f64,
    /// Width and height as shown, after turning.
    size: Option<(u32, u32)>,
    sound: bool,
    subtitles: Option<PathBuf>,
    embedded: bool,
    chapters: Vec<(f64, String)>,
    about: String,
}

pub struct Line {
    pub from: f64,
    pub to: f64,
    pub text: String,
}

pub fn cache() -> Result<PathBuf> {
    let base = match std::env::var_os("XDG_CACHE_HOME").filter(|d| Path::new(d).is_absolute()) {
        Some(d) => PathBuf::from(d),
        None => PathBuf::from(std::env::var_os("HOME").context("HOME is not set")?).join(".cache"),
    };
    let dir = base.join("seyir");
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

fn run(c: &mut Command) -> Result<Vec<u8>> {
    let name = c.get_program().to_string_lossy().into_owned();
    let out = c.stdin(Stdio::null()).output().with_context(|| format!("{name} is not installed"))?;
    if !out.status.success() {
        let e = String::from_utf8_lossy(&out.stderr);
        let lines: Vec<&str> = e.lines().rev().take(6).collect();
        bail!("{name}: {}", lines.into_iter().rev().collect::<Vec<_>>().join("\n"));
    }
    Ok(out.stdout)
}

/// ffmpeg that opens nothing but local files, whatever a playlist inside the file asks for.
fn ffmpeg() -> Command {
    let mut c = Command::new("ffmpeg");
    c.args(["-hide_banner", "-loglevel", "error", "-nostdin", "-protocol_whitelist", "file,pipe"]);
    c
}

/// Keeps a path from being read as an option or as another protocol.
fn local(p: &Path) -> std::ffi::OsString {
    let mut s = std::ffi::OsString::from("file:");
    s.push(p);
    s
}

/// yt-dlp without the person's own settings. YouTube wants a JavaScript program; Node will do.
fn yt_dlp() -> Command {
    let mut c = Command::new("yt-dlp");
    c.args(["--ignore-config", "--no-playlist", "--no-progress", "--quiet", "--no-warnings"]);
    c.args(["--js-runtimes", "node"]);
    c
}

/// Fetches a video once; later calls find it in the cache.
fn fetch(address: &str) -> Result<PathBuf> {
    let name: String = Sha256::digest(address).iter().take(12).map(|b| format!("{b:02x}")).collect();
    let dir = cache()?.join("videos").join(name);
    if dir.join("done").exists() {
        return Ok(dir);
    }
    fs::create_dir_all(&dir)?;
    run(yt_dlp()
        .args(["--match-filters", "!is_live", "--max-filesize", "2G"])
        .args(["-f", "bv*+ba/b", "-S", "res:720,vcodec:av01", "--merge-output-format", "mkv"])
        .arg("--write-info-json")
        .arg("-o")
        .arg(dir.join("video.%(ext)s"))
        .arg("--")
        .arg(address))?;
    ensure!(media(&dir).is_some(), "nothing was fetched: the video is live, larger than 2 GB or not there");
    // Subtitles are a second step: when a site refuses them, the video still counts.
    let info: serde_json::Value = serde_json::from_slice(&fs::read(dir.join("video.info.json"))?)?;
    if let Some(l) = pick_subtitles(&info) {
        let _ = run(yt_dlp()
            .args(["--skip-download", "--write-subs", "--write-auto-subs", "--sub-format", "vtt"])
            .args(["--sub-langs", &l])
            .arg("-o")
            .arg(dir.join("words.%(ext)s"))
            .arg("--")
            .arg(address));
    }
    fs::write(dir.join("done"), "")?;
    Ok(dir)
}

/// Subtitles that people wrote, else the automatic ones in the language of the video.
fn pick_subtitles(info: &serde_json::Value) -> Option<String> {
    let language = info["language"].as_str().unwrap_or("");
    let short = language.split('-').next().unwrap_or("");
    let names = |key: &str| -> Vec<String> {
        info[key].as_object().map(|o| o.keys().cloned().collect()).unwrap_or_default()
    };
    let plain = |s: &String| s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    let written: Vec<String> =
        names("subtitles").into_iter().filter(|n| n != "live_chat" && plain(n)).collect();
    let is_own = |n: &&String| !short.is_empty() && n.split('-').next() == Some(short);
    if let Some(n) = written.iter().find(is_own).or(written.first()) {
        return Some(n.clone());
    }
    let machine: Vec<String> = names("automatic_captions").into_iter().filter(plain).collect();
    machine
        .iter()
        .find(|n| n.ends_with("-orig"))
        .or_else(|| machine.iter().find(|n| *n == language))
        .or_else(|| machine.iter().find(is_own))
        .cloned()
}

fn media(dir: &Path) -> Option<PathBuf> {
    fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).find(|p| {
        p.file_stem().is_some_and(|s| s == "video")
            && p.extension().is_some_and(|e| e != "part" && e != "json" && e != "ytdl")
    })
}

fn open(source: &str) -> Result<Video> {
    let web = source.starts_with("http://") || source.starts_with("https://");
    let (file, dir) = if web {
        let dir = fetch(source)?;
        (media(&dir).context("the fetched video is gone from the cache")?, Some(dir))
    } else {
        let p = Path::new(source);
        ensure!(p.is_absolute(), "give an absolute path or an http(s) address");
        (p.canonicalize().with_context(|| format!("{source} not found"))?, None)
    };
    let seen = run(Command::new("ffprobe")
        .args(["-v", "error", "-protocol_whitelist", "file,pipe", "-of", "json"])
        .args(["-show_format", "-show_streams", "-show_chapters"])
        .arg(local(&file)))?;
    let j: serde_json::Value = serde_json::from_slice(&seen)?;
    let empty = Vec::new();
    let streams = j["streams"].as_array().unwrap_or(&empty);
    let kind = |k: &str| streams.iter().find(move |s| s["codec_type"] == k);
    // A cover picture is not a film.
    let picture =
        streams.iter().find(|s| s["codec_type"] == "video" && s["disposition"]["attached_pic"] != 1);
    let size = picture.and_then(|p| {
        let (w, h) = (p["width"].as_u64()? as u32, p["height"].as_u64()? as u32);
        let turned = p["side_data_list"]
            .as_array()
            .and_then(|l| l.iter().find_map(|d| d["rotation"].as_i64()))
            .is_some_and(|r| r % 180 != 0);
        Some(if turned { (h, w) } else { (w, h) })
    });
    let number = |v: &serde_json::Value| v.as_str().and_then(|s| s.parse::<f64>().ok());
    let length = number(&j["format"]["duration"])
        .or_else(|| picture.and_then(|p| number(&p["duration"])))
        .filter(|l| *l > 0.)
        .context("this file has no length; is it a video?")?;
    let info: serde_json::Value = dir
        .as_ref()
        .and_then(|d| fs::read(d.join("video.info.json")).ok())
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    let beside = ["srt", "vtt"].map(|e| file.with_extension(e)).into_iter().find(|p| p.is_file());
    let fetched = dir.as_ref().and_then(|d| {
        let all = fs::read_dir(d).ok()?.flatten().map(|e| e.path());
        all.into_iter().find(|p| p.extension().is_some_and(|e| e == "vtt"))
    });
    let text_subtitles = kind("subtitle")
        .and_then(|s| s["codec_name"].as_str())
        .is_some_and(|c| ["subrip", "ass", "ssa", "webvtt", "mov_text", "text"].contains(&c));
    Ok(Video {
        title: info["title"]
            .as_str()
            .or(j["format"]["tags"]["title"].as_str())
            .map(str::to_owned)
            .unwrap_or_else(|| file.file_name().unwrap_or_default().to_string_lossy().into_owned()),
        about: info["description"].as_str().unwrap_or("").chars().take(600).collect(),
        chapters: j["chapters"]
            .as_array()
            .unwrap_or(&empty)
            .iter()
            .filter_map(|c| Some((number(&c["start_time"])?, c["tags"]["title"].as_str()?.to_owned())))
            .collect(),
        sound: kind("audio").is_some(),
        embedded: text_subtitles,
        subtitles: beside.or(fetched),
        file,
        length,
        size,
    })
}

pub fn watch(w: &Watch, ears: &speech::Ears) -> Result<Watched> {
    let v = open(&w.source)?;
    let from = w.from.unwrap_or(0.).max(0.);
    let to = w.to.unwrap_or(v.length).min(v.length);
    ensure!(from < to, "the part from {from} to {to} is empty; the video lasts {:.1} s", v.length);
    let n = w.pictures.unwrap_or(16);
    ensure!((1..=36).contains(&n), "pictures must lie between 1 and 36");

    let mut text = format!("Title: {}\nLength: {}", v.title, time(v.length));
    if let Some((w, h)) = v.size {
        text += &format!(", picture {w}x{h}");
    }
    text += &format!("\nWatched: {} to {}\n", time(from), time(to));
    if from == 0. && !v.about.is_empty() {
        text += &format!("Description: {}\n", v.about.replace('\n', " "));
    }
    if !v.chapters.is_empty() {
        text += "Chapters:\n";
        for (t, c) in &v.chapters {
            text += &format!("[{}] {c}\n", time(*t));
        }
    }

    let sheet = if v.size.is_some() {
        let cuts = cuts(&v, from, to)?;
        let times = moments(&cuts, from, to, n);
        let frames = frames(&v, &times)?;
        ensure!(!frames.is_empty(), "no picture could be read from this part");
        text += &format!("Cuts found: {}. Pictures are ordered by time, left to right.\n", cuts.len());
        Some(sheet::sheet(&frames)?)
    } else {
        text += "This file has sound only.\n";
        None
    };

    if w.words.unwrap_or(true) {
        let (lines, origin) = words(&v, from, to, w.language.as_deref(), ears)?;
        text += &format!("\nWhat is said ({origin}):\n");
        let mut spoken = String::new();
        for l in &lines {
            let line = format!("[{}] {}\n", time(l.from), l.text);
            if spoken.len() + line.len() > LONGEST_TEXT {
                spoken += &format!("(cut here; watch from {:.0} for the rest)\n", l.from);
                break;
            }
            spoken += &line;
        }
        text += if spoken.is_empty() { "(nothing)\n" } else { &spoken };
    }
    Ok(Watched { text, sheet })
}

pub fn look(l: &Look) -> Result<Vec<u8>> {
    let v = open(&l.source)?;
    ensure!(v.size.is_some(), "this file has no picture");
    ensure!((0. ..=v.length).contains(&l.at), "the video lasts {:.1} s", v.length);
    let mut p = frame(&v.file, l.at, None)?.with_context(|| format!("no picture at {} s", l.at))?;
    if let Some([x, y, w, h]) = l.part {
        let within = x >= 0. && y >= 0. && w > 0. && h > 0. && x + w <= 1.001 && y + h <= 1.001;
        ensure!(within, "part must lie within the picture, each number from 0 to 1");
        let (pw, ph) = (p.width() as f64, p.height() as f64);
        p = image::imageops::crop_imm(
            &p,
            (x * pw) as u32,
            (y * ph) as u32,
            ((w * pw) as u32).max(1),
            ((h * ph) as u32).max(1),
        )
        .to_image();
        // Small parts are drawn larger, so that small text can be read.
        let grow = (sheet::WIDEST as f64 / p.width().max(p.height()) as f64).min(3.);
        if grow > 1. {
            let (w, h) = ((p.width() as f64 * grow) as u32, (p.height() as f64 * grow) as u32);
            p = image::imageops::resize(&p, w, h, image::imageops::FilterType::CatmullRom);
        }
    }
    let most = sheet::WIDEST as f64 / p.width().max(p.height()) as f64;
    if most < 1. {
        let (w, h) = ((p.width() as f64 * most) as u32, (p.height() as f64 * most) as u32);
        p = image::imageops::resize(&p, w.max(1), h.max(1), image::imageops::FilterType::Triangle);
    }
    sheet::jpeg(&p)
}

/// Moments at which the picture changes at once.
fn cuts(v: &Video, from: f64, to: f64) -> Result<Vec<f64>> {
    // Looking at every picture of a long film takes minutes; key pictures are enough there.
    let long = to - from > 600.;
    let mut c = ffmpeg();
    // This one is told apart by its log, so the log must be on.
    c.args(["-loglevel", "info"]);
    if long {
        c.args(["-skip_frame", "nokey"]);
    }
    c.args(["-ss", &from.to_string(), "-t", &(to - from).to_string(), "-an", "-sn"]);
    c.arg("-i").arg(local(&v.file)).args(["-vf", "scale=160:-2,select='gt(scene,0.3)',showinfo"]);
    c.args(["-f", "null", "-"]);
    let out = c.stdin(Stdio::null()).output().context("ffmpeg is not installed")?;
    let log = String::from_utf8_lossy(&out.stderr);
    Ok(log
        .lines()
        .filter(|l| l.contains("Parsed_showinfo"))
        .filter_map(|l| l.split("pts_time:").nth(1)?.split_whitespace().next()?.parse::<f64>().ok())
        .map(|t| t + from)
        .filter(|t| (from..to).contains(t))
        .collect())
}

/// Even steps through the part, each moved to just after a cut when one falls into it.
fn moments(cuts: &[f64], from: f64, to: f64, n: usize) -> Vec<f64> {
    let step = (to - from) / n as f64;
    (0..n)
        .map(|i| {
            let (a, b) = (from + step * i as f64, from + step * (i + 1) as f64);
            let cut = cuts.iter().find(|c| **c >= a && **c < b);
            // A little later, since a fade may still be going on.
            cut.map_or(a + step / 2., |c| (c + (step / 4.).min(0.4)).min(b))
        })
        .collect()
}

fn frames(v: &Video, times: &[f64]) -> Result<Vec<(String, RgbImage)>> {
    let mut out = Vec::new();
    let width = v.size.map_or(1280, |s| s.0.min(1280));
    for some in times.chunks(6) {
        let got: Vec<_> = std::thread::scope(|s| {
            let all: Vec<_> = some.iter().map(|t| s.spawn(move || frame(&v.file, *t, Some(width)))).collect();
            all.into_iter().map(|h| h.join().expect("reading a picture")).collect()
        });
        for (t, p) in some.iter().zip(got) {
            if let Some(p) = p? {
                out.push((time(*t), p));
            }
        }
    }
    Ok(out)
}

/// The picture at a moment. After the last picture of a film there is none, so near the end the
/// one before is taken.
fn frame(file: &Path, at: f64, width: Option<u32>) -> Result<Option<RgbImage>> {
    for back in [0., 0.2, 1., 3.] {
        if let Some(p) = frame_at(file, (at - back).max(0.), width)? {
            return Ok(Some(p));
        }
    }
    Ok(None)
}

fn frame_at(file: &Path, at: f64, width: Option<u32>) -> Result<Option<RgbImage>> {
    let mut c = ffmpeg();
    c.args(["-ss", &format!("{at:.3}"), "-i"]).arg(local(file)).args(["-frames:v", "1", "-an", "-sn"]);
    if let Some(w) = width {
        c.args(["-vf", &format!("scale={w}:-2")]);
    }
    let png = run(c.args(["-f", "image2pipe", "-c:v", "png", "-"]))?;
    if png.is_empty() {
        return Ok(None);
    }
    Ok(Some(image::load_from_memory(&png)?.into_rgb8()))
}

fn words(
    v: &Video,
    from: f64,
    to: f64,
    language: Option<&str>,
    ears: &speech::Ears,
) -> Result<(Vec<Line>, &'static str)> {
    let within = |mut l: Vec<Line>| {
        l.retain(|l| l.to > from && l.from < to);
        l
    };
    if let Some(s) = &v.subtitles {
        let text = String::from_utf8_lossy(&fs::read(s)?).into_owned();
        return Ok((within(subtitles(&text)), "from subtitles"));
    }
    if v.embedded {
        let mut c = ffmpeg();
        c.arg("-i").arg(local(&v.file)).args(["-map", "0:s:0", "-f", "webvtt", "-"]);
        return Ok((within(subtitles(&String::from_utf8_lossy(&run(&mut c)?))), "from subtitles"));
    }
    if !v.sound {
        return Ok((Vec::new(), "no sound"));
    }
    let mut c = ffmpeg();
    c.args(["-ss", &from.to_string(), "-t", &(to - from).to_string(), "-i"]).arg(local(&v.file));
    c.args(["-vn", "-ac", "1", "-ar", "16000", "-f", "f32le", "-"]);
    let raw = run(&mut c)?;
    let sound: Vec<f32> = raw.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect();
    // The recogniser makes up sentences over silence.
    if sound.iter().all(|s| s.abs() < 0.003) {
        return Ok((Vec::new(), "the sound is silent"));
    }
    Ok((ears.hear(sound, from, language)?, "recognised by a program, may hold mistakes"))
}

/// Reads WebVTT and SubRip. Automatic captions repeat each line as it scrolls up; that is undone.
fn subtitles(text: &str) -> Vec<Line> {
    let text = text.replace("\r\n", "\n");
    let mut out: Vec<Line> = Vec::new();
    let mut shown: Vec<String> = Vec::new();
    for block in text.split("\n\n") {
        let mut lines = block.lines().skip_while(|l| !l.contains("-->"));
        let Some((a, b)) = lines.next().and_then(|l| l.split_once("-->")) else { continue };
        let (Some(from), Some(to)) = (moment(a), moment(b)) else { continue };
        let now: Vec<String> = lines.map(plain).filter(|l| !l.is_empty()).collect();
        let new: Vec<&str> = now.iter().filter(|l| !shown.contains(l)).map(String::as_str).collect();
        if !new.is_empty() {
            out.push(Line { from, to, text: new.join(" ") });
        }
        if !now.is_empty() {
            shown = now;
        }
    }
    out
}

fn plain(line: &str) -> String {
    let (mut s, mut tag) = (String::new(), false);
    for c in line.chars() {
        match c {
            '<' => tag = true,
            '>' if tag => tag = false,
            c if !tag => s.push(c),
            _ => {}
        }
    }
    s.replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn moment(s: &str) -> Option<f64> {
    let s = s.split_whitespace().next()?.replace(',', ".");
    s.split(':').try_fold(0., |a, p| Some(a * 60. + p.parse::<f64>().ok()?))
}

pub fn time(s: f64) -> String {
    let t = (s.max(0.) * 10.).floor() / 10.;
    let (h, m) = (t as u64 / 3600, t as u64 / 60 % 60);
    if h > 0 { format!("{h}:{m:02}:{:02}", t as u64 % 60) } else { format!("{m}:{:04.1}", t % 60.) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrolling_captions_are_said_once() {
        let l = subtitles(
            "WEBVTT\n\n00:00:01.000 --> 00:00:02.000 align:start\nhello <c>there</c>\n\n\
             00:00:02.000 --> 00:00:03.000\nhello there\nhow are you\n\n\
             00:00:03.000 --> 00:00:04.000\nhow are you\n",
        );
        let t: Vec<_> = l.iter().map(|l| (l.from, l.text.as_str())).collect();
        assert_eq!(t, [(1., "hello there"), (2., "how are you")]);
    }

    #[test]
    fn subrip_with_numbers() {
        let l = subtitles("1\r\n01:00:01,500 --> 01:00:02,000\r\nA &amp; B\r\n\r\n2\r\nbroken\r\n");
        assert_eq!(l.len(), 1);
        assert_eq!((l[0].from, l[0].text.as_str()), (3601.5, "A & B"));
    }

    #[test]
    fn moments_follow_cuts_and_stay_in_order() {
        let m = moments(&[12., 13., 31.], 0., 40., 4);
        assert_eq!(m, [5., 12.4, 25., 31.4]);
        assert_eq!(moments(&[], 5., 6., 1), [5.5]);
    }

    #[test]
    fn times() {
        assert_eq!(time(59.96), "0:59.9");
        assert_eq!(time(3725.), "1:02:05");
    }

    #[test]
    fn own_subtitles_before_automatic_ones() {
        let j = serde_json::json!({"language":"tr","subtitles":{"en":[],"tr":[],"live_chat":[]},
            "automatic_captions":{"tr-orig":[]}});
        assert_eq!(pick_subtitles(&j).as_deref(), Some("tr"));
        let j = serde_json::json!({"language":"tr","automatic_captions":{"en":[],"tr":[]}});
        assert_eq!(pick_subtitles(&j).as_deref(), Some("tr"));
        assert_eq!(pick_subtitles(&serde_json::json!({})), None);
    }
}
