---
name: video-script
description: Write a short video script with scenes, voiceover, on-screen text and timing for a stated platform.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file]
---

# Video script

Write a script for a short video that fits its platform and length, with picture and sound planned together.

## Procedure

1. Ask with `ask_user` for the platform, target length, audience, the one message, the call to action, and what footage or presenters are available.
2. Plan the structure: a hook in the first few seconds, the problem or setup, the main content in three beats at most, and the close.
3. Write the script in two columns or paired lines: what is seen (shot, on-screen text, graphics) and what is heard (voiceover, dialogue, music, sound).
4. Time each scene. Spoken English runs about two and a half words per second; trim the voiceover to fit.
5. Keep on-screen text short enough to read in the time shown, and plan captions for viewers with sound off.
6. Mark every claim, statistic or product statement for the user to verify.
7. List the shots and assets needed as a production checklist.
8. Save the script with `write_file` when asked.

## Pitfalls

- Do not run the voiceover over the time limit — the edit will cut the ending, usually the call to action.
- Note music licences as the user's decision — unlicensed tracks get videos muted or removed.
- Do not script people who have not agreed to appear — filming others needs their consent.
- Front-load the hook — most viewers leave within the first seconds.
