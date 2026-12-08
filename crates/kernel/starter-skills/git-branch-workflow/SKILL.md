---
name: git-branch-workflow
description: Create a branch, sync it with the main branch the project's way, and resolve conflicts safely.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [edit_file, run_command]
---

# Git branch workflow

Do work on a branch, keep it current with the main branch, and resolve conflicts without losing anyone's changes.

## Procedure

1. Read the guides that exist (CONTRIBUTING.md, AGENTS.md, CLAUDE.md, README) for branch naming, the name of the main branch, and whether the project rebases or merges. If they are silent, look at recent history with a read-only log query.
2. Check the starting state with `git_status`. If there are uncommitted changes, ask the user whether to commit, stash or keep them before switching branches.
3. Fetch from the remote with `run_command` and create the branch from the up-to-date main branch, named the way the project names branches. With no convention, use a short lowercase hyphenated description of the work.
4. To sync later, fetch again, then:
   - rebase onto the main branch if the project rebases and nobody else uses the branch;
   - merge the main branch in if the project merges or others share the branch;
   - remember that a rebased branch that was already pushed needs a force push, so ask first.
5. When a conflict happens:
   - list the conflicted files with `git_status`;
   - for each file, read both sides and the common base, and work out what each side meant;
   - write a resolution with `edit_file` that keeps the intent of both sides, never one side by default;
   - search the file for leftover conflict markers before staging it;
   - stage the resolved files and continue the rebase or merge with `run_command`.
6. If a resolution is unclear, stop and ask the user. A rebase or merge in progress can be abandoned with its abort command, which returns to the state before it started.
7. After syncing, build and run the tests. A merge without conflicts can still break behaviour.
8. Push only when the user asked for it, and only to the branch's own remote branch. Confirm the result with `git_status`.

## Pitfalls

- Never force-push without asking — and when allowed, use the lease-protected form so others' pushes are not overwritten.
- Never rebase a branch others have pulled without their agreement — it rewrites history they depend on.
- Never hard-reset, clean untracked files or delete branches without asking — the work may exist nowhere else.
- Do not commit directly to the main branch unless the project says to — it skips review.
- Regenerate lockfiles and generated files after a conflict instead of merging them by hand — hand merges leave them inconsistent.
- Sync often and keep branches short-lived — small conflicts are easier to resolve than large ones.
