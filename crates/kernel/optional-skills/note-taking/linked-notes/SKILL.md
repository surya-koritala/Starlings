---
name: linked-notes
description: Capture knowledge as small single-idea notes that link to each other and to an index.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [create_file, edit_file]
---

# Linked notes

Add to a notes collection so that each note holds one idea, can be found later, and is connected to what the user already knows.

## Procedure

1. Learn the collection's conventions with `list_directory` and `read_file` on a few existing notes: file naming, link syntax, front matter, tags and any index notes. Follow them exactly.
2. Split the material to capture into separate ideas. Each idea that can stand alone becomes one note.
3. Search for existing notes on each idea with `grep` over titles and key terms. Extend an existing note with `edit_file` in preference to creating a near-duplicate.
4. Title each new note as a statement or a precise noun phrase, so the title alone says what the note claims.
5. Write the note in your own words, short enough to read at a glance. Put the idea first, then the reasoning or example.
6. Record the source: where the idea came from, with a URL or reference, and mark what is the user's own thought.
7. Link the note to related notes and write a few words beside each link saying why they connect.
8. Add a link from at least one existing note or index to the new note, so it can be reached by browsing.
9. Create the files with `create_file` and re-read each link target with `stat_path` to confirm it exists.
10. Report the notes created, the notes changed and any ideas left unlinked.

## Pitfalls

- One idea per note — a note covering several ideas cannot be linked precisely.
- Never leave a note with no incoming link — an orphan is found only by searching for words the user has forgotten.
- Do not copy source text as the note — a pasted passage records what someone said, not what was understood.
- Do not rename or move existing notes without approval — links from other notes break.
- Keep the source with every note — an idea without its origin cannot be checked or cited later.
- Prefer links over a deep folder tree — an idea belongs in several places and a folder allows only one.
