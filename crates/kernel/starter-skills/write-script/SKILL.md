---
name: write-script
description: Write a small re-runnable automation script with validated input, clear errors and a dry-run flag.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file, edit_file, run_command]
---

# Write a script

Write a small automation script that does one job, fails loudly, and can be run twice without harm.

## Procedure

1. State the job, the inputs, the outputs and what the script changes. Ask the user about anything that deletes or overwrites data.
2. Check the project's scripts directory, task-runner files and the guides that exist (CONTRIBUTING.md, AGENTS.md, CLAUDE.md) for the language, location, naming and style of existing scripts. Reuse shared helpers. If the project has no script language, use the standard shell for simple steps and a general-purpose scripting language once there is real logic.
3. Design it to be safe to re-run:
   - check the current state before acting, and skip work that is already done;
   - create things only if missing, instead of failing when they exist;
   - write to a temporary file and move it into place, so a crash leaves no half-written file;
   - never append to a file in a way a second run would duplicate.
4. Validate input at the start: required arguments present, paths exist, values in range. On bad input, exit with a non-zero code and a message that names the problem.
5. Add a dry-run flag that prints every action without performing it. For destructive actions, make dry run the default if the user agrees.
6. Fail fast. In a shell script, start with strict settings such as `set -euo pipefail` in bash and quote every variable and path. In other languages, let errors stop the script instead of catching and ignoring them.
7. Print progress to standard error and results to standard output. Add a short usage message for `--help`.
8. Read secrets from the environment or a secret store. Never hard-code or print them.
9. Write the script with `write_file`, or change an existing one with `edit_file`, then test it with `run_command`:
   - `--help`, a missing argument and a bad argument;
   - a dry run;
   - a real run in a scratch directory or on test data;
   - a second real run, to prove repeating it is safe.
10. Run the project's linter or a shell checker if one is available. Re-read the script with `read_file` or `git_diff`.

## Pitfalls

- Never test a destructive script on real data first — use a copy or a scratch directory.
- Do not depend on the current working directory — resolve paths from arguments or the script's own location.
- Do not hide errors with blanket catches or `|| true` — silent failures leave a half-done state.
- Keep the script to one job — split it when it grows unrelated modes.
- Check at start that required external tools are installed — a clear early error beats a failure halfway through.
