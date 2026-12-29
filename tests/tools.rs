//! Talks to the built program as Claude Code does.

use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::Duration;

struct Client {
    server: Child,
    to: Option<ChildStdin>,
    from: BufReader<ChildStdout>,
    id: u64,
}

impl Client {
    fn new() -> Self {
        let mut server = Command::new(env!("CARGO_BIN_EXE_seyir"))
            .arg("mcp")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let (to, from) = (server.stdin.take().unwrap(), server.stdout.take().unwrap());
        let mut c = Self { server, to: Some(to), from: BufReader::new(from), id: 0 };
        c.ask(
            "initialize",
            json!({"protocolVersion": "2025-06-18", "capabilities": {},
                   "clientInfo": {"name": "test", "version": "0"}}),
        );
        writeln!(c.to.as_mut().unwrap(), r#"{{"jsonrpc":"2.0","method":"notifications/initialized"}}"#)
            .unwrap();
        c
    }

    fn ask(&mut self, method: &str, params: Value) -> Value {
        self.id += 1;
        let m = json!({"jsonrpc": "2.0", "id": self.id, "method": method, "params": params});
        writeln!(self.to.as_mut().unwrap(), "{m}").unwrap();
        loop {
            let mut line = String::new();
            assert!(self.from.read_line(&mut line).unwrap() > 0, "the server went away");
            let v: Value = serde_json::from_str(&line).unwrap();
            if v["id"] == self.id {
                return v["result"].clone();
            }
        }
    }

    /// The text of the answer, and whether a picture came along.
    fn call(&mut self, tool: &str, arguments: Value) -> Result<(String, bool), String> {
        let r = self.ask("tools/call", json!({"name": tool, "arguments": arguments}));
        let text = r["content"][0]["text"].as_str().unwrap_or_default().to_owned();
        if r["isError"] == true { Err(text) } else { Ok((text, r["content"][1]["type"] == "image")) }
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.server.kill();
        let _ = self.server.wait();
    }
}

fn film(dir: &Path) -> String {
    let p = dir.join("-a film.mkv");
    let ok = Command::new("ffmpeg")
        .args(["-v", "error", "-f", "lavfi", "-i", "color=red:d=2:s=320x240:r=10"])
        .args(["-f", "lavfi", "-i", "color=blue:d=2:s=320x240:r=10"])
        .args(["-filter_complex", "[0][1]concat=n=2[v]", "-map", "[v]", "-c:v", "ffv1"])
        .arg(&p)
        .status()
        .unwrap();
    assert!(ok.success());
    std::fs::write(
        p.with_extension("srt"),
        "1\n00:00:00,500 --> 00:00:01,000\nfirst\n\n2\n00:00:03,000 --> 00:00:03,500\nsecond\n",
    )
    .unwrap();
    p.to_str().unwrap().to_owned()
}

#[test]
fn a_film_is_watched() {
    let dir = tempfile::tempdir().unwrap();
    let (film, mut c) = (film(dir.path()), Client::new());
    let (text, picture) = c.call("video_watch", json!({"source": film})).unwrap();
    assert!(picture && text.contains("Cuts found: 1."), "{text}");
    assert!(text.contains("first") && text.contains("[0:03.0] second"), "{text}");
    let (text, _) = c.call("video_watch", json!({"source": film, "from": 2, "pictures": 1})).unwrap();
    assert!(!text.contains("first") && text.contains("second"), "{text}");
    assert!(c.call("video_look", json!({"source": film, "at": 4, "part": [0, 0, 0.1, 0.1]})).unwrap().1);
}

#[test]
fn bad_requests_are_refused_and_the_server_goes_on() {
    let dir = tempfile::tempdir().unwrap();
    let (film, mut c) = (film(dir.path()), Client::new());
    for a in [
        json!({"source": "/nowhere.mkv"}),
        json!({"source": "film.mkv"}),
        json!({"source": "/etc/passwd"}),
        json!({"source": "file:///etc/passwd"}),
        json!({"source": film, "from": 9}),
        json!({"source": film, "pictures": 0}),
        json!({"source": film, "pictures": 1000000}),
    ] {
        assert!(c.call("video_watch", a.clone()).is_err(), "{a}");
    }
    for part in [json!([0, 0, 2, 2]), json!([-1, 0, 1, 1]), json!([0, 0, 0, 0])] {
        assert!(c.call("video_look", json!({"source": film, "at": 1, "part": part})).is_err());
    }
    assert!(c.call("video_look", json!({"source": film, "at": -1})).is_err());
    assert!(c.call("game_look", json!({})).unwrap_err().contains("game_start"));
    assert!(c.call("game_start", json!({"command": []})).is_err());
    assert!(c.call("game_start", json!({"command": ["no-such-program"]})).is_err());
    assert!(c.call("game_start", json!({"command": ["true"], "layout": "us -x"})).is_err());
    assert!(c.call("video_watch", json!({"source": film, "words": false})).is_ok());
}

#[test]
fn an_argument_that_is_not_text() {
    use std::os::unix::ffi::OsStrExt;
    let out = Command::new(env!("CARGO_BIN_EXE_seyir"))
        .arg(std::ffi::OsStr::from_bytes(b"\xff\xfe"))
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
}

/// A playlist must not make the program read other files or call other machines.
#[test]
fn a_playlist_cannot_reach_the_network() {
    let dir = tempfile::tempdir().unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let list = dir.path().join("a.m3u8");
    let port = listener.local_addr().unwrap().port();
    std::fs::write(
        &list,
        format!(
            "#EXTM3U\n#EXT-X-TARGETDURATION:9\n#EXTINF:9,\nhttp://127.0.0.1:{port}/a.ts\n#EXT-X-ENDLIST\n"
        ),
    )
    .unwrap();
    assert!(Client::new().call("video_watch", json!({"source": list})).is_err());
    assert!(listener.accept().is_err(), "the playlist reached the network");
}

// The tests below need gamescope, bubblewrap and a graphics card:
//   cargo test --test tools -- --ignored

fn page() -> String {
    format!("{}/tests/web/index.html", env!("CARGO_MANIFEST_DIR"))
}

fn folders(pid: u32) -> usize {
    let start = format!("seyir-{pid}-");
    let all = std::fs::read_dir(std::env::temp_dir()).unwrap().flatten();
    all.filter(|e| e.file_name().to_string_lossy().starts_with(&start)).count()
}

fn left_over(pid: u32) -> String {
    let out = Command::new("systemctl")
        .args(["--user", "list-units", "--no-legend", &format!("seyir-{pid}-*")])
        .output()
        .unwrap();
    String::from_utf8(out.stdout).unwrap()
}

#[test]
#[ignore = "needs a graphics card"]
fn a_game_is_played() {
    let mut c = Client::new();
    assert!(c.call("game_start", json!({"command": [page()], "settle": 1})).unwrap().1);
    let bad = json!({"steps": [{"ms": 100, "point": [5000, 0]}]});
    assert!(c.call("game_play", bad).unwrap_err().contains("outside"));
    assert!(c.call("game_play", json!({"steps": [{"ms": 90000}]})).is_err());
    assert!(c.call("game_play", json!({"steps": [{"ms": 100, "keys": ["jump"]}]})).is_err());
    let steps = json!([{"ms": 300, "keys": ["right", "shift"]}, {"ms": 200, "look": [5, 5]}]);
    let (text, picture) = c.call("game_play", json!({"steps": steps, "pictures": 2})).unwrap();
    assert!(picture && text.starts_with("Frozen"), "{text}");
    c.call("game_stop", json!({})).unwrap();
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(left_over(c.server.id()), "");
}

#[test]
#[ignore = "needs a graphics card"]
fn the_sandbox_holds() {
    let home = std::env::var("HOME").unwrap();
    let dir = tempfile::Builder::new().tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::fs::write(dir.path().join("kept"), "before").unwrap();
    let script = format!(
        r#"echo "home: $(ls -A '{home}' | grep -E '^\.(ssh|config|claude|bashrc|local)$' | tr '\n' ' ')"
        echo after > kept && echo "wrote: $(cat kept)"
        touch /etc/x 2>/dev/null && echo ESCAPED etc
        touch '{home}/../x' 2>/dev/null; ls /run/user/$(id -u)/bus 2>/dev/null && echo ESCAPED bus
        (exec 3<>/dev/tcp/127.0.0.1/{port}) 2>/dev/null && echo ESCAPED network
        [ "$(ls -d /proc/[0-9]* | wc -l)" -gt 20 ] && echo ESCAPED processes
        echo "secret: [$SECRET_FOR_TEST]"
        exec glxgears"#
    );
    // SAFETY: set before the server starts; the other tests do not read it.
    unsafe { std::env::set_var("SECRET_FOR_TEST", "leak") };
    let mut c = Client::new();
    let start = json!({"command": ["bash", "-c", script], "folder": dir.path(), "settle": 0.5});
    c.call("game_start", start).unwrap();
    let (log, _) = c.call("game_look", json!({})).unwrap();
    assert!(log.contains("wrote: after"), "{log}");
    assert!(log.contains("secret: []"), "{log}");
    assert!(!log.contains("ESCAPED"), "{log}");
    for hidden in [".ssh", ".config", ".claude", ".bashrc"] {
        assert!(!log.contains(hidden), "{hidden} is visible: {log}");
    }
    assert_eq!(std::fs::read_to_string(dir.path().join("kept")).unwrap(), "before");
}

#[test]
#[ignore = "needs a graphics card"]
fn nothing_outlives_a_killed_server() {
    let mut c = Client::new();
    c.call("game_start", json!({"command": [page()], "settle": 0})).unwrap();
    let pid = c.server.id();
    assert!(!left_over(pid).is_empty());
    c.server.kill().unwrap();
    c.server.wait().unwrap();
    for _ in 0..50 {
        if left_over(pid).is_empty() {
            // The next game takes the folder of the killed server away.
            let mut c = Client::new();
            c.call("game_start", json!({"command": [page()], "settle": 0})).unwrap();
            assert_eq!((folders(pid), folders(c.server.id())), (0, 1));
            c.to = None;
            c.server.wait().unwrap();
            assert_eq!(folders(c.server.id()), 0, "a server that ends well leaves its folder");
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("still there: {}", left_over(pid));
}
