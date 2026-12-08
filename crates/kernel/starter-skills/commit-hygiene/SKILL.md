---
name: commit-hygiene
description: Make small, reviewable commits with messages in the project's convention, free of secrets and junk.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [run_command, git_commit]
---

# Commit hygiene

Turn finished work into commits that are small, explain themselves, and contain only what belongs in them.

## Procedure

1. Commit only when the user asked for commits or the project's workflow expects them.
2. Learn the message convention. Read the guides that exist (CONTRIBUTING.md, AGENTS.md, CLAUDE.md) and any commit-message lint configuration, and look at recent messages with a read-only log query through `run_command`. Use the format the project already uses. If there is none, write a short imperative summary line, a blank line, and a body that says why the change was made.
3. Check the state with `git_status` and `git_diff`. List the separate logical changes in the work.
4. Plan commits so each one does one thing and leaves the project building with tests passing. For example, put a refactor in one commit and the behaviour change in the next.
5. Before staging, check every file you will commit for:
   - secrets such as keys, tokens, passwords and private URLs;
   - build output, caches, logs, editor or system files, and large binaries;
   - leftover debug prints and commented-out code;
   - generated files, which belong only if the project commits them.
6. If junk files keep appearing, propose ignore-file patterns to the user and add them only when they agree.
7. Stage exactly the files for one commit with `run_command`, naming each path, and review the staged diff before committing.
8. Commit. `git_commit` commits every modified tracked file and does not add new files, so use it only when all modified tracked files belong in this commit; otherwise commit the staged set with `run_command`.
9. Run the project's fast checks or tests when practical, then confirm the result with `git_status`.

## Pitfalls

- Never stage with a blanket add-everything command — it sweeps in secrets and junk.
- If a secret was committed, stop and tell the user — removing it needs a history rewrite and a key rotation, both their call.
- Do not amend, rebase or force-push commits others may already have — that rewrites shared history.
- Do not bypass commit hooks — they are the project's own checks.
- Add sign-off, co-author or attribution lines only when the project or the user requires them — they carry meaning.
- Keep unrelated formatting out of a functional commit — it buries the real change.
