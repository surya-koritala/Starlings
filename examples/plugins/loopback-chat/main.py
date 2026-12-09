#!/usr/bin/env python3
"""A chat platform plugin: what is sent to the chat named echo comes back as a message. Standard library only."""
import json
import sys

INBOX = []
SENT = []

TOOLS = []


def handle(method, params):
    if method == "initialize":
        return {"protocolVersion": "2025-06-18", "capabilities": {"tools": {}},
                "serverInfo": {"name": "loopback-chat", "version": "1.0.0"}}
    if method == "ping":
        return {}
    if method == "tools/list":
        return {"tools": TOOLS}
    if method == "starlings/platform/poll":
        events, INBOX[:] = list(INBOX), []
        return {"events": events}
    if method == "starlings/platform/send":
        chat, text = params.get("chat"), params.get("text")
        if not isinstance(chat, str) or not isinstance(text, str):
            raise ValueError("'chat' and 'text' must be strings")
        SENT.append([chat, text])
        if chat == "echo":
            INBOX.append({"type": "message", "chat": chat, "user": "loopback", "text": text})
        return {"id": "m%d" % len(SENT)}
    if method == "starlings/platform/edit":
        index = int(str(params.get("id", "m0"))[1:]) - 1
        if not 0 <= index < len(SENT):
            raise ValueError("no such message")
        SENT[index][1] = params.get("text", "")
        return {}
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
