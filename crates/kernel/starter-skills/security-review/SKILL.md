---
name: security-review
description: Check a change for common security flaws such as injection, secrets, authorization and unsafe input.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: []
---

# Security review

Check a change for common security problems and report each one with evidence and a fix. This skill only reads.

## Procedure

1. Get the change: `git_diff` for uncommitted work, `read_file` for a patch file, `web_fetch` for a public change page, or ask the user for the diff.
2. Read any security policy or threat notes that exist (SECURITY.md, CONTRIBUTING.md, AGENTS.md, CLAUDE.md, design documents) and apply their rules.
3. Find where untrusted data enters: network requests, command-line arguments, files, environment variables, messages, stored user content and model output. Trace each input with `grep` and `read_file` to where it is used.
4. Check each category:
   - injection: input that reaches SQL, shell commands, templates, interpreters, regular expressions, logs or HTML without parameters or escaping;
   - secrets: keys, tokens, passwords or private URLs in code, tests, configuration, logs or error messages;
   - authentication and authorization: every new action checks who is calling and whether they may act on this object;
   - paths and files: user-controlled paths, path traversal, archive extraction, symbolic links, temporary files, file permissions;
   - unsafe deserialization: formats that can build arbitrary objects or run code from untrusted data;
   - network: requests to user-supplied URLs, disabled certificate checks, unencrypted transport;
   - cryptography: home-made schemes, weak algorithms, predictable tokens, comparisons that leak timing;
   - resource limits: input sizes, loops, recursion or allocations an attacker controls;
   - dependencies: new or changed packages, their source, upkeep, license and known advisories.
5. For each finding, record the location, the attack in one sentence (who sends what to cause what), the severity and a concrete fix.
6. Rate severity by impact and reachability as critical, high, medium or low. State what you assumed about who can reach the code.
7. Report findings from most to least severe, then list the areas you could not check.

## Pitfalls

- Show the path from input to the dangerous use for each finding — a finding without a path is a guess.
- Do not copy real secrets into the report — name the file and line and say the secret must be rotated.
- Do not try attacks against live systems — review the code only, unless the user provides a safe target.
- Keep going after the first finding — problems tend to cluster.
- Mark low-confidence findings as such — false alarms make real ones easier to ignore.
