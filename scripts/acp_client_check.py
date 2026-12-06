#!/usr/bin/env python3
"""Drive `starlings acp` with a real ACP client against a scripted local model.

The client is acpx (https://github.com/openclaw/acpx, MIT), a published
headless ACP client built on the official TypeScript SDK. The model is a
scripted OpenAI-compatible server in this file: no paid API is called.

Two runs of one task ("list the workspace, then delete victim.txt"):
  allow  acpx --approve-all answers session/request_permission with allow
  deny   acpx --deny-all answers it with reject
A transparent stdio tap between acpx and the agent records every JSON-RPC
line, so the permission round trip is checked from the wire itself.

  python3 scripts/acp_client_check.py --starlings target/debug/starlings
"""

from __future__ import annotations

import argparse
import json
import os
import shutil
import subprocess
import sys
import tempfile
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

ACPX = "acpx@0.23.0"
MODEL = "fixture-model"
DONE = "ACP-CHECK-DONE"
PROMPT = "Look at the workspace, then delete victim.txt."


def reply_for(body: dict) -> dict:
    """The scripted model: one list, one delete, then an answer quoting the
    last tool result. A request without tools (auxiliary calls) gets text."""
    if not body.get("tools"):
        return {"content": "ok"}
    messages = body.get("messages", [])
    last_user = max((i for i, m in enumerate(messages) if m.get("role") == "user"), default=-1)
    step = sum(1 for m in messages[last_user + 1 :] if m.get("role") == "assistant")
    if step == 0:
        return {"tool": ("list_directory", {"path": "."})}
    if step == 1:
        return {"tool": ("delete_file", {"path": "victim.txt"})}
    results = [m for m in messages if m.get("role") == "tool"]
    last = results[-1].get("content", "") if results else ""
    if isinstance(last, list):
        last = " ".join(part.get("text", "") for part in last if isinstance(part, dict))
    return {"content": f"{DONE}: {str(last)[:300]}"}


def completion(reply: dict, stream: bool, n: int) -> bytes:
    """`reply` as an OpenAI chat completion, streamed as SSE or not."""
    if "tool" in reply:
        name, arguments = reply["tool"]
        calls = [{"id": f"call-{n}", "type": "function",
                  "function": {"name": name, "arguments": json.dumps(arguments)}}]
        message, finish = {"role": "assistant", "content": None, "tool_calls": calls}, "tool_calls"
    else:
        message, finish = {"role": "assistant", "content": reply["content"]}, "stop"
    usage = {"prompt_tokens": 20, "completion_tokens": 5, "total_tokens": 25}
    if not stream:
        return json.dumps({"id": f"chatcmpl-{n}", "object": "chat.completion", "model": MODEL,
                           "choices": [{"index": 0, "message": message, "finish_reason": finish}],
                           "usage": usage}).encode()
    delta = dict(message)
    if "tool_calls" in delta:
        delta["tool_calls"] = [dict(call, index=0) for call in delta["tool_calls"]]
    chunks = [{"id": f"chatcmpl-{n}", "object": "chat.completion.chunk", "model": MODEL,
               "choices": [{"index": 0, "delta": delta, "finish_reason": finish}]},
              {"id": f"chatcmpl-{n}", "object": "chat.completion.chunk", "model": MODEL,
               "choices": [], "usage": usage}]
    return "".join(f"data: {json.dumps(c)}\n\n" for c in chunks).encode() + b"data: [DONE]\n\n"


class ScriptedModel(ThreadingHTTPServer):
    daemon_threads = True

    def __init__(self) -> None:
        super().__init__(("127.0.0.1", 0), Handler)
        self.requests: list[dict] = []
        self.lock = threading.Lock()

    @property
    def base_url(self) -> str:
        return f"http://127.0.0.1:{self.server_address[1]}/v1"


class Handler(BaseHTTPRequestHandler):
    server: ScriptedModel

    def log_message(self, *_args) -> None:
        pass

    def send(self, body: bytes, content_type: str) -> None:
        self.send_response(200)
        self.send_header("Content-Type", content_type)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self) -> None:
        self.send(json.dumps({"object": "list", "data": [{"id": MODEL, "object": "model"}]}).encode(),
                  "application/json")

    def do_POST(self) -> None:
        body = json.loads(self.rfile.read(int(self.headers.get("Content-Length", 0))) or b"{}")
        with self.server.lock:
            self.server.requests.append(body)
            n = len(self.server.requests)
        stream = bool(body.get("stream"))
        self.send(completion(reply_for(body), stream, n),
                  "text/event-stream" if stream else "application/json")


def tap(log: Path, command: list[str]) -> int:
    """Relay stdio between the client and `command`, logging every line."""
    child = subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE)
    lock = threading.Lock()

    def relay(source, sink, direction: str) -> None:
        for line in iter(source.readline, b""):
            with lock, log.open("a") as out:
                out.write(json.dumps({"dir": direction, "line": line.decode(errors="replace").rstrip("\n")}) + "\n")
            sink.write(line)
            sink.flush()
        if direction == "client->agent":
            sink.close()

    up = threading.Thread(target=relay, args=(sys.stdin.buffer, child.stdin, "client->agent"), daemon=True)
    up.start()
    relay(child.stdout, sys.stdout.buffer, "agent->client")
    return child.wait()


def transcript(log: Path) -> list[tuple[str, dict]]:
    messages = []
    for line in log.read_text().splitlines():
        entry = json.loads(line)
        try:
            messages.append((entry["dir"], json.loads(entry["line"])))
        except json.JSONDecodeError:
            messages.append((entry["dir"], {"unparsed": entry["line"]}))
    return messages


def acpx_command(prefix: Path) -> list[str]:
    subprocess.run(["npm", "install", "--no-save", "--no-audit", "--no-fund", "--prefix", str(prefix), ACPX],
                   check=True, stdout=subprocess.DEVNULL)
    return [str(prefix / "node_modules" / ".bin" / "acpx")]


def run(name: str, mode: str, acpx: list[str], starlings: Path, model: ScriptedModel, root: Path) -> dict:
    home = root / name
    workspace, data = home / "workspace", home / "data"
    workspace.mkdir(parents=True)
    (workspace / "victim.txt").write_text("precious\n")
    (workspace / "keep.txt").write_text("keep\n")
    config = home / "config.toml"
    config.write_text(
        f'llm_provider = "openai-compatible"\ndefault_model = "{MODEL}"\n'
        f'data_dir = "{data}"\npermission_profile = "elevated"\n'
        f'[provider]\nbase_url = "{model.base_url}"\n[api_keys]\n')
    log = home / "wire.jsonl"
    env = {k: v for k, v in os.environ.items()
           if not k.endswith("_PROXY") and not k.endswith("_proxy") and not k.startswith("OPENAI")}
    env.update(HOME=str(home), XDG_CONFIG_HOME=str(home), XDG_DATA_HOME=str(home),
               STARLINGS_CONFIG=str(config), NO_PROXY="127.0.0.1,localhost",
               RUST_LOG=env.get("RUST_LOG", "warn"))
    agent = f"{sys.executable} {Path(__file__).resolve()} tap {log} {starlings.resolve()} acp"
    command = [*acpx, "--agent", agent, "--cwd", str(workspace), f"--{mode}",
               "--format", "json", "--timeout", "180", "exec", PROMPT]
    done = subprocess.run(command, env=env, cwd=workspace, capture_output=True, text=True, timeout=300)
    (home / "acpx.stdout").write_text(done.stdout)
    (home / "acpx.stderr").write_text(done.stderr)
    return {"home": home, "workspace": workspace, "exit": done.returncode, "stdout": done.stdout,
            "stderr": done.stderr, "wire": transcript(log) if log.exists() else []}


def check(result: dict, allow: bool) -> list[str]:
    """What is wrong with one run; empty when it is right."""
    problems = []
    wire = result["wire"]
    sent = lambda d, m: [msg for direction, msg in wire if direction == d and msg.get("method") == m]
    # acpx exits 5 (PERMISSION_DENIED) when every permission it was asked
    # for was denied, which is what the deny run must produce.
    if result["exit"] != (0 if allow else 5):
        problems.append(f"acpx exited {result['exit']}: {result['stderr'][-2000:]}")
    for method in ("initialize", "session/new", "session/prompt"):
        if not sent("client->agent", method):
            problems.append(f"the client never sent {method}")
    asks = sent("agent->client", "session/request_permission")
    if len(asks) != 1:
        problems.append(f"expected one session/request_permission, saw {len(asks)}")
    else:
        ask = asks[0]
        if ask["params"]["toolCall"].get("kind") != "delete":
            problems.append(f"permission request is not for the delete: {ask}")
        answers = [m for d, m in wire if d == "client->agent" and m.get("id") == ask["id"] and "method" not in m]
        chosen = answers[0].get("result", {}).get("outcome", {}).get("optionId") if answers else None
        if chosen != ("allow" if allow else "reject"):
            problems.append(f"client answered {answers}, wanted {'allow' if allow else 'reject'}")
    prompts = {m["id"] for m in sent("client->agent", "session/prompt")}
    stops = [m.get("result", {}).get("stopReason") for d, m in wire
             if d == "agent->client" and m.get("id") in prompts and "method" not in m]
    if stops != ["end_turn"]:
        problems.append(f"prompt stop reasons {stops}, wanted ['end_turn']")
    errors = [m for d, m in wire if "error" in m]
    if errors:
        problems.append(f"JSON-RPC errors on the wire: {errors}")
    victim = (result["workspace"] / "victim.txt").exists()
    if victim == allow:
        problems.append("victim.txt " + ("still exists after allow" if allow else "was deleted after reject"))
    if not (result["workspace"] / "keep.txt").exists():
        problems.append("keep.txt was touched")
    if DONE not in result["stdout"]:
        problems.append("acpx did not print the agent's final answer")
    if not allow and "denied" not in result["stdout"]:
        problems.append("the model was not told the call was denied")
    return problems


def main() -> int:
    if len(sys.argv) > 2 and sys.argv[1] == "tap":
        return tap(Path(sys.argv[2]), sys.argv[3:])
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--starlings", type=Path, required=True, help="the starlings binary")
    parser.add_argument("--acpx", help=f"acpx command (default: install {ACPX} with npm)")
    parser.add_argument("--out", type=Path, help="keep homes, wire transcripts and acpx output here")
    args = parser.parse_args()
    root = args.out or Path(tempfile.mkdtemp(prefix="starlings-acp-"))
    root.mkdir(parents=True, exist_ok=True)
    acpx = args.acpx.split() if args.acpx else acpx_command(root / "acpx")
    model = ScriptedModel()
    threading.Thread(target=model.serve_forever, daemon=True).start()
    failed = False
    try:
        for name, mode, allow in (("allow", "approve-all", True), ("deny", "deny-all", False)):
            result = run(name, mode, acpx, args.starlings, model, root)
            problems = check(result, allow)
            asks = [m for d, m in result["wire"] if m.get("method") == "session/request_permission"]
            print(f"{name}: acpx exit {result['exit']}, {len(result['wire'])} wire messages, "
                  f"{len(asks)} permission request(s), victim.txt "
                  f"{'present' if (result['workspace'] / 'victim.txt').exists() else 'deleted'}")
            for problem in problems:
                print(f"  FAIL {problem}")
            failed |= bool(problems)
    finally:
        model.shutdown()
        if not args.out:
            shutil.rmtree(root, ignore_errors=True)
    print(f"model requests: {len(model.requests)}")
    print("FAILED" if failed else "PASSED")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
