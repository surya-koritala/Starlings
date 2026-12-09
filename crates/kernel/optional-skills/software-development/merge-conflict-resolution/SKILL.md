---
name: merge-conflict-resolution
description: Resolve merge or rebase conflicts by understanding both sides, then verify the build and tests.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [edit_file, run_command]
---

# Merge conflict resolution

Resolve conflicts so that the intent of both sides survives, and prove the combined result builds and passes its tests.

## Procedure

1. See the state with `git_status`: which operation is in progress (merge, rebase, cherry-pick), which files are conflicted, and which merged cleanly.
2. Read the project's guides (AGENTS.md, CONTRIBUTING.md) for its rules on merge against rebase and on generated or lock files.
3. Understand each side before editing. Through `run_command`, read the log and diff of each branch since their common ancestor for the conflicted files. Write one line per side stating what it was trying to do.
4. Switch the conflict display to the three-way style that also shows the common ancestor, when the repository does not already use it. Seeing the original makes each side's change visible.
5. Resolve each file by type:
   - source code: combine both intents with `edit_file`; when both sides changed the same logic, rewrite the passage so both behaviours hold rather than choosing one;
   - lock files and other generated files: take one side whole, then regenerate with the project's own tool;
   - one side deleted or moved a file the other edited: apply the edit at the new location, or confirm the deletion with the user;
   - binary files: ask the user which version to keep.
6. During a rebase, remember that "ours" is the branch being rebased onto and "theirs" is the commit being replayed, the reverse of a merge. Check with the diff rather than trusting the labels.
7. Search every resolved file with `grep` for leftover conflict markers (lines beginning with seven `<`, `=` or `>` characters).
8. Check the files that merged cleanly as well. With `git_diff`, look for a renamed function still called by its old name, a duplicated import, or a changed signature with an unchanged caller.
9. Build, run the tests for the touched modules and then the full suite and linters with `run_command`.
10. Stage the resolved files by name and continue the operation with `run_command`. In a rebase with many commits, repeat from step 1 for each stop.
11. When the conflict is too tangled to resolve with confidence, abort the operation, which restores the starting state, and ask the user with `ask_user` how they want the two changes combined.

## Pitfalls

- Never resolve by taking one whole side to make the markers go away — the other side's work is silently deleted.
- Do not hand-edit a lock file's conflict — regenerate it, or the file no longer matches the manifest.
- Do not treat "no markers left" as resolved — a merge can be textually clean and still broken, so only the build and tests show it.
- Do not force-push a rebased shared branch without the user's approval — it rewrites history others have based work on.
- Do not discard uncommitted work to get out of a bad state — abort the operation, which is the safe exit.
- Keep unrelated cleanup out of the resolution — reviewers cannot tell a conflict fix from a new change.
