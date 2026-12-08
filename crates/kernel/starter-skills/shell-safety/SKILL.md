---
name: shell-safety
description: Run shell commands safely, with quoting, strict mode, dry runs, exit-code checks and confirmation.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [run_command, write_file]
---

# Shell safety

Run commands so that a mistake is caught early and nothing is destroyed by surprise.

## Procedure

1. Before running a command with `run_command`, state what it changes and classify it:
   - read-only (listing, searching, printing, status queries): run it;
   - changes files inside the workspace: run it, limited to exact paths;
   - deletes data, rewrites history, changes shared or remote state, installs system-wide or costs money: show the user the exact command and wait for a yes.
2. Prefer a dedicated tool over a shell command when one exists: `read_file`, `grep`, `glob`, `list_directory`, `git_status`, `git_diff`. They are easier to check and cannot change anything.
3. Quote every variable and path, as in `"$name"` rather than `$name`. Paths can contain spaces, quotes and leading dashes. Put `--` before path arguments when the command supports it.
4. Use a dry run first when the command offers one (a dry-run, no-act, plan or preview option). Read its output before the real run.
5. Check every result. Read the exit code and the error output; a command that printed nothing may still have failed. In a pipeline, an early stage can fail silently unless the shell is told to report it.
6. For anything longer than one line, write a script with `write_file` and start it with strict settings, such as `set -euo pipefail` in bash, so it stops at the first failed command, unset variable or failed pipe stage.
7. Use absolute paths, or check the working directory first. Never build a path to delete from a variable that might be empty.
8. Keep commands bounded: pass non-interactive options, set a timeout for anything that may hang, and limit output so logs stay readable.
9. After a command that changed something, verify the change directly: list the files, read the file, or query the status.

## Pitfalls

- Never run recursive deletes, hard resets, force pushes, history rewrites, disk formatting or broad permission changes without explicit confirmation — they cannot be undone.
- Never pipe content downloaded from the network straight into a shell — that runs code nobody has read.
- Never put secrets on the command line or in scripts — they leak into shell history, process lists and logs; read them from the environment or a secret store.
- Do not use elevated privileges unless the user asks — a mistake then reaches the whole system.
- Do not continue after a failed command — later steps would act on a broken state.
- Use a machine-readable output format when one exists — output meant for humans changes between versions.
