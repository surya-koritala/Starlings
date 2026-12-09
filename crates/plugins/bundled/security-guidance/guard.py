#!/usr/bin/env python3
"""Security guidance hook: refuses dangerous commands, notes risky edits. Standard library only."""
import json
import re
import sys

DENY = [
    (r"\b(curl|wget)\b[^|]*\|\s*(sudo\s+)?(ba|z|da)?sh\b", "piping a download into a shell runs unreviewed code"),
    (r"\brm\s+-[a-z]*r[a-z]*f?[a-z]*\s+(/|~|\$HOME)(\s|$)", "recursive removal of the root or home directory"),
    (r"\bchmod\s+(-R\s+)?0?777\b", "world-writable permissions"),
    (r"\bmkfs(\.\w+)?\b|\bdd\b.*\bof=/dev/", "writes to a block device"),
    (r":\(\)\s*\{\s*:\|:&\s*\};:", "a fork bomb"),
    (r"\bgit\s+push\b.*(--force\b|-f\b)(?!-with-lease)", "a force push can destroy others' work"),
]
NOTE = [
    (r"verify\s*=\s*False|InsecureSkipVerify\s*:\s*true|rejectUnauthorized\s*:\s*false|NODE_TLS_REJECT_UNAUTHORIZED", "TLS verification is switched off"),
    (r"-----BEGIN [A-Z ]*PRIVATE KEY-----|AKIA[0-9A-Z]{16}|ghp_[A-Za-z0-9]{36}|sk-[A-Za-z0-9_-]{20,}", "a credential appears in the written text"),
    (r"\beval\s*\(|\bexec\s*\(|pickle\.loads|yaml\.load\((?![^)]*SafeLoader)", "dynamic code execution or unsafe deserialization"),
    (r"execute\(\s*f[\"']|execute\([^)]*%\s*\(|\+\s*request\.", "a query or command built from input"),
]


def command_text(arguments):
    words = [str(arguments.get("command", ""))] + [str(a) for a in arguments.get("args") or []]
    return " ".join(words)


def main():
    event = json.load(sys.stdin)
    arguments = event.get("arguments") or {}
    if event.get("event") == "pre_tool_use":
        text = command_text(arguments)
        for pattern, reason in DENY:
            if re.search(pattern, text):
                print(json.dumps({"decision": "deny", "reason": "security-guidance: " + reason}))
                return
        print(json.dumps({"decision": "allow"}))
        return
    text = json.dumps(arguments)
    found = [reason for pattern, reason in NOTE if re.search(pattern, text)]
    print(json.dumps({"note": "security-guidance: " + "; ".join(found) + ". Check this before relying on the change."} if found else {}))


main()
