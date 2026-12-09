---
name: dialogue-polish
description: Revise fictional dialogue so each character sounds distinct and scenes carry subtext.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [edit_file, write_file]
---

# Dialogue polish

Improve the dialogue in a scene so it sounds spoken, gives each character a voice, and moves the scene forward.

## Procedure

1. Read the scene with `read_file`. Ask with `ask_user` what the scene must achieve and who the characters are, when not clear.
2. For each speaker note their goal in the scene, what they hide, and two traits of their speech (vocabulary, sentence length, habits).
3. Mark lines that explain what both characters already know, lines that state feelings outright, and lines that any character could say.
4. Rewrite those lines so characters pursue their goals and talk around what they hide.
5. Cut greetings, small talk and repeated names unless they do work in the scene.
6. Use "said" or no tag where the speaker is clear; replace adverbs on tags with action beats.
7. Read the scene for rhythm: vary line length, and let an important line stand alone.
8. Show the changes side by side, and apply them with `edit_file` only after the user approves, or save a new version with `write_file`.

## Pitfalls

- Keep the author's plot facts and character decisions — polishing must not change the story.
- Do not flatten dialect or voice into standard prose — distinct voices are the point.
- Avoid exposition through dialogue ("As you know...") — it reads as artificial.
- Never overwrite the manuscript without approval — writers often need the earlier version.
