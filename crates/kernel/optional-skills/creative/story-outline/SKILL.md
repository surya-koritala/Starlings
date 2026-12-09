---
name: story-outline
description: Develop a story outline from a premise, with characters, stakes, turning points and scene list.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file]
---

# Story outline

Turn a story idea into an outline whose parts cause one another, so the writer can draft from it.

## Procedure

1. Ask the user with `ask_user` for the premise, genre, intended length, audience and anything already decided. Read existing notes with `read_file`.
2. State the premise in one sentence: a character, what they want, what stands in the way and what is at risk.
3. Define the main character: an outward goal, an inner need or flaw, and how they differ at the end.
4. Define the opposing force with its own goal and reasons, so the conflict comes from two sides wanting things.
5. Set the stakes and make them grow: what is lost on failure at the start, the middle and the end.
6. Place the turning points: the event that starts the story, the choice that commits the character, a midpoint that changes the situation, the lowest point, the climax and the resolution.
7. Write the scene list. For each scene give its place and time, who wants what, what changes, and how it causes the next scene.
8. Check causation: connect each pair of scenes with "therefore" or "but". Fix or cut any scene joined only by "and then".
9. Track subplots and planted details in a list, each with where it is set up and where it pays off.
10. Write the outline with `write_file` and list the open questions and the choices the writer still has to make.

## Pitfalls

- Keep the writer's premise and voice — the outline serves their story, not a replacement for it.
- Do not resolve the central problem by coincidence — an ending the characters did not earn feels cheated.
- Every scene must change something — a scene that leaves the situation as it was can be cut.
- Do not copy plots, characters or settings from existing works — imitation invites comparison and copyright trouble.
- Offer alternatives at major choices — one fixed path hides the decisions that belong to the writer.
