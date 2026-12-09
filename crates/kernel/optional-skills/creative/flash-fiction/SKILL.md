---
name: flash-fiction
description: Write a very short story under a strict word limit, with one moment of change.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file]
---

# Flash fiction

Write a complete story in a very small space, built around one moment that changes something.

## Procedure

1. Ask with `ask_user` for the word limit, any prompt or theme, the genre and the audience.
2. Choose one character, one place and one moment; there is no room for more.
3. Start in the middle of the action and let the title carry setup when it can.
4. Make every detail do two jobs: show setting and character, or hint at the past.
5. Build to a turn in the final lines: a reveal, a decision or a changed understanding.
6. End close to the turn; trust the reader to infer what follows.
7. Count words and trim to the limit, cutting adverbs and filler first.
8. Present the story with its word count and save it with `write_file` when asked.

## Pitfalls

- Exceeding the limit by even a few words can disqualify a competition entry — count exactly.
- Do not try to cover years of plot — flash fiction works on one moment.
- Avoid twist endings that depend on hidden information — they feel like a trick, not a story.
- Do not reuse another writer's text — even short passages are protected.
