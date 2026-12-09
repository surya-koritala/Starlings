---
name: daily-journal
description: Keep a dated journal entry with a consistent template, appended to and never overwritten.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [create_file, edit_file, run_command]
---

# Daily journal

Maintain a daily journal in the user's notes so each day has one entry in the same shape, built up through the day.

## Procedure

1. Find the journal location and conventions with `list_directory` and `read_file` on recent entries: file naming, date format, headings and language. Ask the user with `ask_user` when no journal exists yet.
2. Get the current date and time zone from the system through a read-only `run_command` call or from the user. Do not assume the date.
3. Check whether an entry for that date exists with `stat_path`. If it does, add to it with `edit_file`; if not, create it with `create_file` from the template.
4. Use the user's template. When there is none, propose one with sections for plan, log, notes and reflection, and have the user approve it once.
5. Record entries in the user's words. Add a time to log lines, and keep each line to one event or thought.
6. Carry forward unfinished plan items from the previous entry when the user wants it, marking them as carried and leaving the earlier entry unchanged.
7. Link to related notes, projects or files mentioned in the entry using the collection's link syntax.
8. At the end of the day, prompt the user for the reflection section with two or three fixed questions, and write their answers as given.
9. Confirm the file was written by reading it back with `read_file`, and report its path.

## Pitfalls

- Never overwrite or rewrite an existing entry — a journal's value is that it records what was written at the time.
- Do not invent or embellish content — the entry is the user's record, not a composition.
- Never guess the date — an entry filed under the wrong day corrupts the sequence.
- Keep the journal private — do not copy its content into reports, shared files or memory unless the user asks.
- Do not offer diagnosis or therapy in response to personal entries — record what is said and suggest qualified help only when the user asks or describes a crisis.
