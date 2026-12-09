---
name: storyboard-shots
description: Turn a script or concept into a shot-by-shot storyboard list with framing, motion and timing.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file]
---

# Storyboard shot list

Break a script or idea into numbered shots so a crew or an animator knows exactly what to capture.

## Procedure

1. Read the script with `read_file` and ask with `ask_user` for the format (live action, animation, slides), aspect ratio, length and available equipment.
2. Split the script into scenes, then each scene into shots at every change of view, subject or action.
3. For each shot record: shot number, framing (wide, medium, close-up, insert), angle, camera movement, subject and action, dialogue or sound, and duration.
4. Vary framing to guide attention: establish with a wide shot, move closer for emotion or detail.
5. Keep screen direction consistent across a cut so motion and eyelines match.
6. Note transitions, on-screen text and effects for the edit.
7. Total the durations and compare with the target length; trim or merge shots to fit.
8. Write the shot list as a table with `write_file`, plus a simple sketch description per shot for whoever draws the frames.

## Pitfalls

- Check total duration before production — an over-long board means cutting shots that were already paid for.
- Do not plan shots in places that need permission without noting it — filming on private property or crowds may need consent and permits.
- Keep shot numbers stable after review — renumbering confuses the crew.
- Plan coverage for key moments — one angle leaves no options in the edit.
