---
name: comic-script
description: Write a comic or strip script with page and panel breakdowns, dialogue and art notes.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file]
---

# Comic script

Write a script an artist can draw from, broken into pages and panels with clear descriptions and lettering.

## Procedure

1. Ask with `ask_user` for the format (strip, short story, full issue), page count, style, audience and the story.
2. Plan the beats per page; for a strip, set up in early panels and land the joke or turn in the last.
3. Break each page into panels, usually three to six, with fewer panels for big moments.
4. For each panel write: what is seen (setting, characters, action, expression), the camera distance, and only what can be drawn in one image.
5. Add lettering under each panel: speech, thought, captions and sound effects, labelled by speaker.
6. Keep word balloons short; a panel holds about twenty-five words before it crowds the art.
7. Put page turns to work: a reveal goes on the left-hand page after a turn.
8. Save the script with `write_file` in a page and panel layout.

## Pitfalls

- Describe one moment per panel — two actions in one panel cannot be drawn.
- Too much text crowds the art — cut dialogue before cutting panels.
- Do not use characters from existing comics without rights — they are protected.
- Keep descriptions brief and visual — the artist needs a picture, not prose.
