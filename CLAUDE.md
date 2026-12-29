# Seyir

- `src/server.rs`: the MCP tools. `video.rs`: pictures and words of a video. `speech.rs`: Whisper. `game.rs`: sandbox, freezing, playing. `screen.rs`: keys, pointer, pictures of the hidden screen. `sheet.rs`: contact sheets. `crates/clock`: the library that hides frozen time from a game.
- Tests: `cargo test`; with a graphics card also `cargo build --workspace && cargo test --test tools -- --ignored`. `cargo clippy --workspace --all-targets -- -D warnings`.
- By hand: `tools/call.py`. Package: `tools/package.sh`.
- Pictures must come from gamescope. Reading windows over X11 gives old frames, since Xwayland flips game frames past the window.
- The keyboard layout of the hidden screen arrives with the first key; `Screen::open` taps Shift for it.
- The hidden screen dies with the thread that started it (`PR_SET_PDEATHSIG`). Games stay on the one stage thread.
- The game's cgroup is frozen, never the screen's: pictures are taken of a frozen game.
- `clock`: every function that takes an absolute deadline must add the frozen time back, or the game spins.
- README in Turkish, code and tool texts in English.
