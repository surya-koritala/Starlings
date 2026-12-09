---
name: subtitle-timing
description: Fix subtitle timing by offset or drift, and check reading speed, overlaps and format validity.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [run_command, write_file]
---

# Subtitle timing

Make a subtitle file line up with its video and meet basic readability limits, keeping the original file.

## Procedure

1. Read the subtitle file with `read_file` and identify its format, encoding, cue count, and first and final cue times.
2. Get the video's duration and frame rate with ffprobe through `run_command`.
3. Measure the error at two points. Ask the user with `ask_user` for the time a line is actually spoken near the start and near the end, or detect speech onsets with an audio tool when one is installed.
4. Diagnose: the same error at both points is a constant offset; an error that grows steadily is drift from a frame-rate mismatch; an error that jumps is a cut or an inserted segment.
5. Write the correction as a script with `write_file` that parses cue times and writes a new file. Apply a shift for an offset, a linear scale plus shift computed from the two points for drift, and separate shifts per segment for jumps.
6. Keep the cue text, order and styling untouched, and write the output in the same format and in UTF-8.
7. Run the script with `run_command`, then validate the output: times ascending, no negative times, end after start, no overlapping cues, numbering continuous.
8. Check readability: flag cues shorter than about one second, longer than about seven, with more than two lines, or faster than roughly seventeen characters per second.
9. Spot-check three places, near the start, the middle and the end, against the video or the user's observations.
10. Report the diagnosis, the correction applied, the flagged cues and the output path.

## Pitfalls

- Never overwrite the original subtitle file — a wrong scale factor cannot be worked back exactly after rounding.
- Do not fix drift with an offset — it will be right at one point and wrong everywhere else.
- Preserve the encoding or convert deliberately to UTF-8 — a wrong guess turns accented letters into garbage.
- Do not edit timestamps with text replacement — times need arithmetic that carries across seconds, minutes and hours.
- Do not change wording while fixing timing — translation and transcription are separate tasks with their own review.
- Check the result against the same video file the user will play — different releases have different cuts.
