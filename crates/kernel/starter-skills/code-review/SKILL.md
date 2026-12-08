---
name: code-review
description: Review a diff for correctness, risk, tests and conventions, and report findings by severity.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: []
---

# Code review

Review a change and report its problems in order of severity. This skill only reads and reports; it changes nothing.

## Procedure

1. Get the change. Use `git_diff` for uncommitted work, `read_file` for a patch file, or `web_fetch` for a public change page. If the change is already committed and none of these work, ask the user for the diff.
2. Learn the purpose from the description, the linked request, or the user. Review against what the change is meant to do.
3. Read the project's rules that exist: CONTRIBUTING.md, AGENTS.md, CLAUDE.md, the lint and format configuration, and the CI configuration. Review against these rules, not personal taste.
4. Read each changed file around the diff, not only the changed lines. Use `grep` to find callers of changed functions and other places that need the same change.
5. Check, in this order:
   - correctness: logic errors, off-by-one, empty or missing values, error paths, concurrency, resource leaks, wrong units;
   - compatibility: changed public interfaces, data formats, configuration and migrations;
   - security: untrusted input, secrets, permissions (use the security-review skill for depth);
   - tests: a test covers the new behaviour or the fixed bug, and would fail without the change;
   - conventions and readability: naming, structure, comments, and docs or changelog where the project requires them.
6. For each finding, record the file and line, what is wrong, why it matters, and a concrete fix.
7. Rank each finding:
   - blocker: wrong behaviour, data loss, security hole, broken build;
   - major: likely bug, missing test for new behaviour, risky design;
   - minor: clarity, naming, small inconsistencies;
   - nit: optional style points.
8. Report blockers first. End with a one-line verdict and the questions the code could not answer.

## Pitfalls

- Cite the exact file and line for every finding — vague comments cannot be acted on.
- Mark a finding "unverified" when you could not confirm it — false alarms erode trust in real ones.
- Do not restate at length what the diff does — the author knows; spend words on problems.
- Do not demand style changes the project's linters and guides do not require — they slow review for no gain.
- Do not edit files during a review — the author owns the fix.
- Say so when a diff is too large to review well, and suggest how to split it — a rushed review misses bugs.
