---
name: short-story-draft
description: Write a short story draft to a brief covering length, genre, point of view and audience.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file]
---

# Draft a short story

Write a complete short story that meets the user's brief and reads as one finished piece, not a summary.

## Procedure

1. Pin down the brief with `ask_user` when missing: target length, genre, audience and age range, point of view, tense, and any must-have element or theme.
2. Use `memory_query` for the user's stated style preferences or earlier stories they want matched.
3. Sketch privately before writing: one protagonist with a want, an obstacle that blocks it, a turning point, and an ending that changes something.
4. Choose the opening moment as late as possible: start in a scene with an action or a line of dialogue, not with background.
5. Write scene by scene. Each scene has a purpose (raise the stakes, reveal, or turn) and ends with a reason to read on.
6. Show feeling through action, detail and speech; keep explanation of emotions short.
7. Keep the point of view and tense fixed unless the brief asks otherwise.
8. Land the ending on the turning point's consequence. Avoid tying every thread; one clear change is enough.
9. Revise once for length (within ten percent of the target), repeated words, and dialogue tags beyond "said".
10. Give the story with a title and a two-line note on choices made. Save it with `write_file` only when the user asks for a file.

## Pitfalls

- Do not open with weather, waking up or a long backstory — these delay the story and lose readers.
- Do not imitate a living author's text closely or reuse their characters — that risks copying protected work.
- Keep content suitable for the stated audience — a story for children has different limits than one for adults.
- Do not explain the theme at the end — a stated moral flattens the story.
- Do not drift past the length limit — many outlets reject entries over their word count.
