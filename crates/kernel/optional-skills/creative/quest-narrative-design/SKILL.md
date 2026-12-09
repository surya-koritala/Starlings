---
name: quest-narrative-design
description: Design a game quest or narrative beat with goals, characters, choices and player rewards.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file]
---

# Quest narrative design

Design a quest that fits a game's world and mechanics, with a clear player goal, meaningful choices and consequences.

## Procedure

1. Ask with `ask_user` for the game's genre, tone, setting notes, the player's level or stage, available mechanics (combat, dialogue, puzzles, stealth) and the quest's length.
2. Read any world document or existing quest the user supplies with `read_file` to stay consistent with names and rules.
3. Write the hook: who gives the quest, why the player should care, and the stated goal.
4. Lay out the steps as objectives the player can see, each using a different mechanic where possible.
5. Add a twist or reveal that changes the meaning of the goal partway through.
6. Design at least one real choice with two or more outcomes, and state the consequence of each for the world, characters or rewards.
7. Write key dialogue lines for the quest giver and the turning point, short and in the character's voice.
8. List rewards, failure states, and any state the game must track (flags, reputation).
9. Save the design as a quest document with `write_file`.

## Pitfalls

- Every choice needs a visible consequence — choices that change nothing feel fake to players.
- Keep the objective text clear even when the story is mysterious — lost players quit.
- Check names and lore against the world document — contradictions break immersion and cost rewrites.
- Track the state each branch creates — untracked branches become bugs.
