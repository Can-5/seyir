#!/usr/bin/env python3
"""Calls tools of a running-from-source Seyir, for trying things by hand.

tools/call.py OUT_DIR '[["video_watch", {"source": "/a.mp4"}], ...]'
Pictures go to OUT_DIR/1.jpg, 2.jpg and so on. With - in place of the list, one call is read from
each line of standard input, so that a game can be played by looking at it in between.
"""
import base64, json, pathlib, subprocess, sys, time

out = pathlib.Path(sys.argv[1])
out.mkdir(parents=True, exist_ok=True)
root = pathlib.Path(__file__).resolve().parent.parent
binary = next(p for p in (root / "target/debug/seyir", root / "target/release/seyir") if p.exists())
server = subprocess.Popen([binary, "mcp"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)


def send(message):
    server.stdin.write(json.dumps({"jsonrpc": "2.0", **message}) + "\n")
    server.stdin.flush()


def ask(number, method, params):
    send({"id": number, "method": method, "params": params})
    while True:
        answer = json.loads(server.stdout.readline())
        if answer.get("id") == number:
            return answer


client = {"name": "call", "version": "0"}
ask(0, "initialize", {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": client})
send({"method": "notifications/initialized"})
calls = map(json.loads, sys.stdin) if sys.argv[2] == "-" else json.loads(sys.argv[2])
for i, (name, arguments) in enumerate(calls, 1):
    began = time.time()
    answer = ask(i, "tools/call", {"name": name, "arguments": arguments})
    result = answer.get("result", {"content": [], "error": answer.get("error")})
    failed = " FAILED" if result.get("isError") or result.get("error") else ""
    print(f"== {i} {name} {time.time() - began:.1f}s{failed} {result.get('error') or ''}")
    for part in result["content"]:
        if part["type"] == "text":
            print(part["text"], flush=True)
        else:
            (out / f"{i}.jpg").write_bytes(base64.b64decode(part["data"]))
server.stdin.close()
server.wait(15)
