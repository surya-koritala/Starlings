#!/usr/bin/env python3
"""A model provider plugin: answers with the last user message. Standard library only."""
import json
import sys

TOOLS = []


def handle(method, params):
    if method == "initialize":
        return {"protocolVersion": "2025-06-18", "capabilities": {"tools": {}},
                "serverInfo": {"name": "echo-model", "version": "1.0.0"}}
    if method == "ping":
        return {}
    if method == "tools/list":
        return {"tools": TOOLS}
    if method == "starlings/provider/models":
        return {"models": [{"id": "echo-1", "context_window": 8192}]}
    if method == "starlings/provider/complete":
        users = [m for m in params.get("messages", []) if m.get("role") == "user"]
        text = users[-1].get("content", "") if users else ""
        return {"content": "echo: %s" % text, "finish_reason": "stop",
                "usage": {"input_tokens": len(text) // 4 + 1, "output_tokens": len(text) // 4 + 2}}
    raise KeyError(method)


def main():
    for line in sys.stdin:
        try:
            message = json.loads(line)
        except ValueError:
            continue
        if "id" not in message:
            continue
        try:
            reply = {"jsonrpc": "2.0", "id": message["id"],
                     "result": handle(message.get("method"), message.get("params") or {})}
        except KeyError as error:
            reply = {"jsonrpc": "2.0", "id": message["id"],
                     "error": {"code": -32601, "message": "method not found: %s" % error}}
        except ValueError as error:
            reply = {"jsonrpc": "2.0", "id": message["id"],
                     "error": {"code": -32602, "message": str(error)}}
        sys.stdout.write(json.dumps(reply) + "\n")
        sys.stdout.flush()


main()
