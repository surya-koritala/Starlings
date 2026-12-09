---
name: ffmpeg-recipes
description: Convert, trim, resize and extract audio or video with ffmpeg, verifying inputs and outputs.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [run_command]
---

# FFmpeg recipes

Carry out common audio and video conversions with ffmpeg so the output is what was asked for and the source file is never harmed.

## Procedure

1. Confirm ffmpeg and ffprobe are installed by running their version commands with `run_command`. If they are missing, tell the user how to install them and stop.
2. Inspect the input with ffprobe through `run_command`: container, duration, each stream's codec, resolution, frame rate, bit rate, sample rate and channels.
3. Write down the target: container, codecs, resolution, quality or size limit, and the time range.
4. Choose the recipe:
   - change container only: copy the streams with `-c copy`;
   - trim: give `-ss` and `-to`, and re-encode when the cut must be frame-accurate;
   - resize: use the scale filter with one dimension set to -2 to keep the aspect ratio and an even size;
   - compress video: use a constant-quality setting such as `-crf` with a preset;
   - extract audio: use `-vn` with an audio codec, or copy the audio stream;
   - make a short animated image: generate a palette first, then apply it.
5. Always write to a new output path. Check with `stat_path` that it does not exist, and never pass the overwrite flag unless the user approved replacing that file.
6. Test on a short section first, such as ten seconds with `-t 10`, and inspect the result with ffprobe.
7. Run the full command with `run_command`, with a timeout sized to the input's duration.
8. Verify the output with ffprobe: duration matches the target, the expected streams exist, and the size is plausible. Check audio and video stay in sync near the end.
9. Report the exact command used, the input and output properties, and any stream that was dropped.
10. Ask the user with `ask_user` before removing the original or any intermediate file.

## Pitfalls

- Never write the output over the input — ffmpeg reads while it writes and the file is destroyed.
- Do not re-encode when a stream copy will do — every re-encode loses quality and takes time.
- Put `-ss` before the input for speed and after it for accuracy — the position changes how seeking works.
- Map streams explicitly when there are several audio or subtitle tracks — the default selection drops the others.
- Keep width and height even — many encoders reject odd dimensions.
- Check licences and rights before converting material for distribution — technical ability to copy is not permission.
