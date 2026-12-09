---
name: screenplay-format
description: Write or convert a scene into standard screenplay format with headings, action and dialogue.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file]
---

# Screenplay format

Write a scene, or convert prose, into conventional screenplay layout that readers in film and television expect.

## Procedure

1. Read the source with `read_file` and ask with `ask_user` for the medium (feature, television, short) and the output format (plain text, Fountain markup, or a file for a screenwriting app).
2. Start each scene with a scene heading: INT. or EXT., the location, and the time of day.
3. Write action in present tense, describing only what can be seen or heard, in short paragraphs of a few lines.
4. Capitalize a character's name the first time they appear in action.
5. Format dialogue blocks: character name in caps, an optional short parenthetical, then the line.
6. Turn prose thoughts and backstory into visible action or dialogue, or cut them.
7. Use transitions sparingly and only where the cut itself matters.
8. Estimate length at roughly one page per minute of screen time and report it.
9. Save the script with `write_file`, using Fountain syntax when the user wants to import it into a screenwriting tool.

## Pitfalls

- Do not write camera directions unless the user is also directing — readers find them intrusive.
- Keep action paragraphs short — dense blocks are skimmed and missed.
- Do not include what cannot be filmed (thoughts, memories as narration) — it signals an unready script.
- Keep character names consistent — a renamed character confuses casting and readers.
