---
name: character-profile
description: Create a character profile with goals, flaws, history, voice and arc for fiction or games.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file]
---

# Character profile

Build a character sheet that tells a writer how this person thinks, speaks and changes over the story.

## Procedure

1. Ask with `ask_user` for the story's genre, the character's role (protagonist, rival, mentor, side character) and any fixed facts.
2. Define the core: what the character wants (outer goal), what they need (inner lack), and the belief that keeps them from it.
3. Add a flaw that causes trouble in the plot, and a strength that is the same trait seen from another side.
4. Write a short history with two or three formative events that explain the belief and the flaw.
5. Describe the voice: vocabulary, sentence length, a habit of speech, what they never say. Give three sample lines.
6. Note appearance only as far as it matters to the story or how others react to them.
7. Map relationships to other characters: what each wants from the other.
8. Sketch the arc: belief at the start, the test, and belief at the end (changed, or held at a cost).
9. Save the profile with `write_file`.

## Pitfalls

- A character needs a want that drives action — a list of traits alone does not move a story.
- Avoid stereotypes built on ethnicity, gender, disability or other identity — they harm readers and weaken the character.
- Do not base a profile on a real private person — it raises privacy and defamation concerns.
- Keep the flaw active in the plot — a flaw that never costs anything is decoration.
