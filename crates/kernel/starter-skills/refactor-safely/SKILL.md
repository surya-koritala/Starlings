---
name: refactor-safely
description: Restructure code without changing its behaviour, in small steps checked by tests after each one.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [edit_file, write_file, apply_patch, delete_file, run_command]
---

# Refactor safely

Change the structure of code while keeping its observable behaviour the same. Every step leaves the code building and the tests passing.

## Procedure

1. State the goal in one sentence, and list what must not change: public interfaces, outputs, error types and messages, file and wire formats, performance limits.
2. Read the guides that exist (CONTRIBUTING.md, AGENTS.md, CLAUDE.md) and the lint configuration for rules on structure and naming.
3. Find every use of the code you will touch with `grep` and `glob`: callers, tests, scripts, documentation and configuration. Note uses by name that a compiler will not catch, such as reflection, string lookups, serialized field names and templates.
4. Run the tests that cover the code with `run_command` and confirm they pass before you start. If coverage is thin, first add tests that record the current behaviour.
5. Plan a sequence of small, mechanical steps: rename, extract, inline, move, change a signature. Do one kind of step at a time.
6. For each step:
   - make the change with `edit_file` or `apply_patch`, use `write_file` for a new module, and use `delete_file` only for a file that is now empty and unreferenced;
   - build and run the affected tests;
   - if anything fails, fix it or undo the step before going on.
7. When the new structure is in place, run the full test suite, the formatter and the linters.
8. Re-read the whole change with `git_diff`. Look for behaviour that slipped: changed defaults, reordered side effects, different error types, changed log output.
9. Report what moved where, and the tests that show behaviour is unchanged.

## Pitfalls

- Do not fix bugs or add features in the same change — reviewers cannot tell a deliberate change from an accident; note them for a separate change.
- Keep public names and serialized formats stable unless asked — callers outside the repository may depend on them.
- Search the whole tree when renaming, not one file — a missed reference in dynamic code fails only at runtime.
- Never delete code that looks unused without searching for every reference — it may be loaded by name.
- Stop and ask when a step needs a behaviour change to continue — that is no longer a refactor.
