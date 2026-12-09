---
name: mood-board-brief
description: Assemble a written mood board of colours, type, imagery and references for a creative direction.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file, create_directory]
---

# Mood board brief

Describe a visual direction in words and references so a team can agree on a look before design starts.

## Procedure

1. Ask with `ask_user` for the project, audience, three words for the feeling, and any brand colours or fonts that must stay.
2. Propose two or three distinct directions, each with a name and one sentence of intent.
3. For each direction describe: colour palette (named colours with their role), typography (style of typeface for headings and body), imagery style (photography or illustration, lighting, subjects), texture and layout feel.
4. Find references with `web_search` and record their links and what each shows; do not download others' images unless the user asks and the licence allows.
5. When the user supplies their own images, organize them with `create_directory` into one folder per direction.
6. Note what each direction is not, to prevent drift.
7. Write the mood board document with `write_file`, one section per direction, and ask the user to pick one.

## Pitfalls

- References are for direction only — reproducing others' photos or artwork in final work needs a licence.
- Check colour contrast for text early — attractive palettes often fail readability.
- Keep directions truly different — three variants of one idea do not help a choice.
- Respect fixed brand assets — a direction that drops the brand's colours will be rejected late.
