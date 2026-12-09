---
name: macos-notes-tidy
description: Organize a cluttered set of desktop notes or folders into a clear structure, with approval first.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [run_command, write_file, create_directory]
---

# Tidy desktop notes and folders

Turn a pile of loose notes, downloads or desktop files into a small, named structure the user can keep up, changing nothing before they approve the plan.

## Procedure

1. Ask the user with `ask_user` which location to tidy (a notes export, the Desktop, Downloads or a named folder) and what they mainly use it for.
2. Take an inventory without changing anything: `glob` or `run_command` (`ls -la`, `mdls` for dates) for files, or an exported notes folder read with `read_file`. Record name, type, size and last change.
3. Group items by purpose, not by file type: active projects, reference, personal admin, and items to archive. Mark duplicates by name and size.
4. Propose a structure of at most seven top-level folders with plain names, and a table of item, current place, proposed place.
5. Show the plan and get approval with `ask_user`. Ask separately about any item proposed for the bin.
6. Create the approved folders with `create_directory` and move items with `run_command` (`mv -n`, which never overwrites). Move in small batches and list each batch.
7. For notes that live inside an app, write the plan to a file with `write_file` and give the user the steps, or use an approved AppleScript, rather than editing the app's database.
8. Write a short index file at the top of the structure saying what belongs in each folder.
9. Report what moved, what stayed and anything left for the user to decide.

## Pitfalls

- Never delete or empty the bin without explicit approval of the exact items — personal files are often the only copy.
- Do not edit an app's internal storage directly — it can corrupt the whole library.
- Use moves that refuse to overwrite — two files with one name otherwise lose one silently.
- Keep the folder count small — a deep tree is abandoned within weeks.
- Leave synced cloud folders in place unless the user confirms — moving them can trigger large re-uploads.
