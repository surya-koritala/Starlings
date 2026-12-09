---
name: knowledge-note
description: Turn rough notes on a topic into a structured, linkable knowledge note with sources.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file, edit_file]
---

# Structured knowledge note

Turn scattered jottings, highlights or chat snippets about one topic into a single clean note the user can find and reuse later.

## Procedure

1. Read the rough material with `read_file` or take it from the message. Ask with `ask_user` for the notes folder and the format it uses (plain Markdown, wiki links, tags).
2. Check the folder with `glob` and `grep` for an existing note on the same topic; extend it rather than creating a duplicate.
3. Name the single idea the note is about in a title that is a statement or a clear noun phrase.
4. Write a summary of two or three sentences that someone could read alone.
5. Organize the body under short headings: key points, how it works or why it matters, examples, and open questions.
6. Keep the user's own insights distinct from quoted or copied material, and put a source (link, book and page, person) beside every quoted or factual claim.
7. Add links to related existing notes found in step 2, and two to five tags that match tags already in use.
8. Mark gaps and contradictions in the rough notes as open questions instead of resolving them by guessing.
9. Save with `write_file` for a new note, or `edit_file` for an existing one after confirming with `ask_user`, using the folder's file-naming style.

## Pitfalls

- Do not add facts that were not in the rough notes without marking them and their source — the note must stay trustworthy.
- One idea per note — mixed notes become hard to link and find.
- Do not invent new tags when an existing tag fits — tag sprawl breaks search.
- Never overwrite an existing note without approval — notes are often the only record.
