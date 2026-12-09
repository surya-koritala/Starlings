"""Run-backend driver for Modal sandboxes.

Started by Starlings with `isolation = "modal"`. Speaks the run-backend
driver protocol on standard input and output: one JSON object per line
(`open`, `run`, `close`). Needs the `modal` package and a Modal token
(`modal token new`, or MODAL_TOKEN_ID and MODAL_TOKEN_SECRET).
"""

import sys

# Run with `python -c`: never import from the current directory.
sys.path[:] = [entry for entry in sys.path if entry not in ("", ".")]

import base64  # noqa: E402
import json  # noqa: E402


def encode(data):
    if isinstance(data, str):
        data = data.encode("utf-8", "replace")
    return base64.b64encode(data or b"").decode("ascii")


def main():
    import modal

    sandbox = None
    owned = False
    for line in sys.stdin:
        line = line.strip()
        if not line:
            continue
        request = json.loads(line)
        reply = {"id": request.get("id")}
        try:
            op = request.get("op")
            if op == "open":
                options = request.get("options") or {}
                if options.get("sandbox_id"):
                    sandbox = modal.Sandbox.from_id(options["sandbox_id"])
                else:
                    app = modal.App.lookup(
                        options.get("app") or "starlings", create_if_missing=True
                    )
                    arguments = {
                        "app": app,
                        "image": modal.Image.from_registry(
                            options.get("image") or "debian:stable-slim"
                        ),
                        "timeout": int(options.get("timeout_minutes") or 60) * 60,
                    }
                    if options.get("cpus"):
                        arguments["cpu"] = float(options["cpus"])
                    if options.get("memory_mb"):
                        arguments["memory"] = int(options["memory_mb"])
                    sandbox = modal.Sandbox.create(**arguments)
                    owned = True
                reply["ok"] = True
                # Input is sent through scripts, not the process's stdin.
                reply["stdin"] = False
            elif op == "run":
                process = sandbox.exec(
                    "sh",
                    "-c",
                    request["script"],
                    timeout=int(request.get("timeout_secs") or 600),
                )
                stdout = process.stdout.read()
                stderr = process.stderr.read()
                reply["exit_code"] = process.wait()
                reply["stdout_base64"] = encode(stdout)
                reply["stderr_base64"] = encode(stderr)
            elif op == "close":
                if sandbox is not None and owned:
                    sandbox.terminate()
                reply["ok"] = True
            else:
                reply["error"] = "unknown op %r" % (op,)
        except Exception as error:  # reported to the caller, never fatal
            reply["error"] = "%s: %s" % (type(error).__name__, error)
        sys.stdout.write(json.dumps(reply) + "\n")
        sys.stdout.flush()
        if request.get("op") == "close":
            return


if __name__ == "__main__":
    main()
