---
name: watch-and-play
description: How to watch a video (file or web address) and how to play or test a game, web page or windowed program with the Seyir tools. Use when the user asks to watch, summarise or look something up in a video, or to play, try or test a game or a graphical program.
---

# Watch and play

## Video

1. `video_watch` on the whole thing, 16 pictures. Read title, chapters and words first; they show where things happen.
2. Again with `from` and `to` around each part that matters. 9 to 16 pictures over 5 to 30 seconds show a movement.
3. `video_look` for one moment, with `part` for small text.

Between two pictures anything may have happened. Say what you saw and heard, and name the times. You do not hear music or tone of voice, only words. For speech without subtitles, take parts of up to ten minutes.

## Games

`game_start` with the command and the game's folder. The game runs in a sandbox: no network unless `network` is true, no home folder, and changes to its folder are thrown away. It is frozen between calls, so take the time to think.

- Look first: which picture, which keys, where am I, what comes next.
- Slow scenes and menus: one play of a few seconds. Fast scenes: 200 to 800 ms, then look again.
- Learn the controls early: hold one key for 300 ms and see how far it goes. Use that measure afterwards.
- Overlap keys by naming them together in a step; a key named in the next step too stays down.
- For games that hold the pointer use `look`; for menus use `point` with `buttons`.
- When a play did nothing, call `game_look`: the log often tells why.
- For Turkish or other letters in text fields, start with `layout`, e.g. "tr".

Testing a game means playing it: win once, lose once, pause, resize where possible, and do what no player should do. Report what you saw, not what the source promises.

Do not play online games against other people with this: most forbid automatic play. Sound is not available, and programs that insist on Wayland, Steam's own service or an anti-cheat do not start.
