#!/usr/bin/env python3
"""A hook plugin: reads one event on standard input, writes one reply. Standard library only."""
import json
import sys

event = json.load(sys.stdin)
if event.get("event") == "pre_tool_use":
    arguments = event.get("arguments") or {}
    words = [arguments.get("command", "")] + list(arguments.get("args") or [])
    forced = "push" in words and any(word in ("--force", "-f", "--force-with-lease") for word in words)
    reply = {"decision": "deny", "reason": "force pushes are refused by the no-force-push plugin"} if forced else {"decision": "allow"}
else:
    reply = {"note": "written by the agent; review before committing"}
print(json.dumps(reply))
