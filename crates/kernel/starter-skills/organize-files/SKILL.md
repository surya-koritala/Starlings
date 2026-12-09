---
name: organize-files
description: Tidy a directory safely with an inventory, an approved layout, a dry run and an undo list.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [run_command, write_file, create_directory]
---

# Organize files

Reorganize a directory so nothing is lost, nothing is deleted without approval, and every move can be reversed.

## Procedure

1. Confirm the exact directory and its scope with `ask_user`: whether subdirectories are included and whether anything must stay where it is.
2. Take an inventory with `list_directory` and `glob`, and use `stat_path` for sizes and modification times. Count files by type, age and size.
3. Find what must not move: version-control directories, project roots (a directory with a build or package file), application data, and anything other programs refer to by path. Exclude them.
4. Find likely duplicates by comparing checksums through `run_command`, not names. List them; do not act on them.
5. Propose a layout: a short tree of target directories and one rule per directory that says what goes there. Keep it shallow and reuse the directories the user already has.
6. Write the plan as a list of source and destination pairs with `write_file`, in a file outside the directory being organized. This is the dry run.
7. Show the user the layout, the number of moves, any name collisions and the duplicate list. Proceed only after they approve through `ask_user`.
8. Create the target directories with `create_directory`, then move files with `run_command` using a no-overwrite option, one plan line at a time.
9. Write an undo list with `write_file`: every completed move reversed, in reverse order.
10. Verify the file count and total size before and after match, and report what moved, what was skipped and where the undo list is.

## Pitfalls

- Never delete, including duplicates and empty-looking files — only the user can judge what is disposable, so list candidates and ask.
- Never let a move overwrite an existing file — a name collision silently destroys one of the two.
- Do not rename files unless asked — names are how the user and their other programs find things.
- Do not move files inside a project or application directory — builds and programs break when paths change.
- Stop at the first failed move and report — continuing past an error leaves a state the undo list does not describe.
- Treat synced and network directories with extra care — a move there can propagate to other devices before it can be undone.
