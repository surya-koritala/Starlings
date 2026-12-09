#!/usr/bin/env python3
"""A tool plugin: counts words, lines and characters. Standard library only."""
import json
import sys

TOOLS = [{
    "name": "count_words",
    "description": "Count the words, lines and characters of a text.",
    "inputSchema": {"type": "object", "properties": {"text": {"type": "string"}}, "required": ["text"]},
    "annotations": {"readOnlyHint": True},
}]


def handle(method, params):
    if method == "initialize":
        return {"protocolVersion": "2025-06-18", "capabilities": {"tools": {}},
                "serverInfo": {"name": "word-count", "version": "1.0.0"}}
    if method == "ping":
        return {}
    if method == "tools/list":
        return {"tools": TOOLS}
    if method == "tools/call":
        text = params.get("arguments", {}).get("text")
        if not isinstance(text, str):
            raise ValueError("'text' must be a string")
        counts = {"words": len(text.split()), "lines": len(text.splitlines()), "characters": len(text)}
        return {"content": [{"type": "text", "text": json.dumps(counts)}]}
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
