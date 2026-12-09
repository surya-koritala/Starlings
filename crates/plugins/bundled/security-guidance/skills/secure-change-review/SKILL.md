---
name: secure-change-review
description: Review a set of code changes for security problems and report them by severity.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [run_command]
---

# Secure change review

Read a change the way an attacker would and report what it lets them do, most severe first.

## Procedure

1. Get the change: `git diff` (and `git diff --staged`) through `run_command`, or the files the user names. Read each changed file whole with `read_file`, not just the hunks.
2. Map the trust boundaries the change touches: input from users, files, the network, environment variables, other services and the model itself.
3. Check each boundary for the common classes: injection (SQL, shell, template, path), missing authentication or authorization, secrets in code or logs, unsafe deserialization, disabled TLS verification, weak randomness for tokens, and unbounded resource use.
4. Check dependencies the change adds: name spelling, maintainer, version pin and known advisories (`npm audit`, `cargo audit`, `pip-audit` where available).
5. For every finding, write: severity (critical, high, medium, low), file and line, what an attacker does, and the smallest fix.
6. Say plainly what was not reviewed, so the user knows the limits of the review.

## Pitfalls

- Do not report style or generic advice as findings — noise hides the real problems.
- Do not rate severity without a concrete attack — a finding the user cannot reproduce will be dismissed.
- Never run code from the change to test an exploit without the user's approval — the change may be hostile.
