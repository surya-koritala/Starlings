---
name: tabletop-session-prep
description: Prepare a tabletop role-playing session with a recap, scenes, characters, secrets and backups.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file]
---

# Tabletop session prep

Prepare the notes a game master needs to run one session, flexible enough to survive whatever the players decide.

## Procedure

1. Read the campaign notes and the previous session's log with `read_file`, and ask the game master with `ask_user` for the system, the party's level and members, the session length, and any content limits the table agreed.
2. Write a recap of four or five sentences: where things stand, unresolved threads and what each character was pursuing.
3. Write a strong start: the situation the session opens on, with something happening that calls for a decision.
4. List three to five possible scenes as situations, not scripts. For each give the location, who is there, what they want and what could change.
5. Write ten or so secrets and clues the players could discover, each not tied to one place or person, so they can be revealed wherever the players go.
6. Prepare the characters the party is likely to meet: name, appearance in a phrase, goal, attitude and one distinctive manner.
7. Prepare encounters with the rules reference the system needs. Take statistics from the rulebook or reference document the table owns with `read_file` or `web_fetch`, and note the source page.
8. Give each player character one hook tied to their background or goals.
9. Add backups: a list of spare names, one flexible extra encounter, and a way to end the session at a satisfying point if time runs short.
10. Check the plan against the session length and write a one-page sheet with `write_file`, with rewards and the questions left open for the next session.

## Pitfalls

- Prepare situations, not plots — players go where a script does not, and a scripted outcome removes their choices.
- Do not make progress depend on one roll or one clue — a single failure then stops the game.
- Respect the table's agreed content limits — the game is for everyone at it.
- Do not invent rules or statistics and present them as official — cite the book or mark them as home-made.
- Keep the notes to what will be used at the table — long prose cannot be scanned mid-game.
- Do not reproduce long passages of published adventures or rulebooks — they are under copyright and the table already owns them.
