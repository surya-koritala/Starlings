#!/usr/bin/env python3
"""A memory provider plugin: recalls earlier exchanges that share words with the query. Standard library only."""
import json
import sys

EXCHANGES = []

TOOLS = []


def handle(method, params):
    if method == "initialize":
        return {"protocolVersion": "2025-06-18", "capabilities": {"tools": {}},
                "serverInfo": {"name": "recall-notes", "version": "1.0.0"}}
    if method == "ping":
        return {}
    if method == "tools/list":
        return {"tools": TOOLS}
    if method == "starlings/memory/sync":
        EXCHANGES.append((params.get("session", ""), params.get("user", ""), params.get("assistant", "")))
        return {}
    if method == "starlings/memory/prefetch":
        words = {w for w in str(params.get("query", "")).lower().split() if len(w) > 3}
        hits = ["- %s -> %s" % (user, answer) for _, user, answer in EXCHANGES
                if words & set(user.lower().split())]
        return {"text": "\n".join(hits[-int(params.get("top_k", 5)):]) or None}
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
