---
name: image-batch-processing
description: Resize, convert or rename a batch of images through a script, with a sample run and originals kept.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [run_command, write_file, create_directory]
---

# Image batch processing

Apply the same operation to many images without losing originals, metadata the user needs, or quality.

## Procedure

1. Confirm the operation with `ask_user`: target format, dimensions or longest side, quality, naming pattern, and what should happen to metadata.
2. Take an inventory with `glob` and `stat_path`: count, formats, total size. Read dimensions, colour profile and orientation of a sample with an image tool through `run_command`.
3. Check which image tool is installed with `run_command` and use it. Stop and tell the user what to install if none is available.
4. Create a separate output directory with `create_directory`. Originals are never modified in place.
5. Write the batch as a script with `write_file`: it loops over the inventory, writes each result to the output directory, skips outputs that already exist, and logs every failure.
6. Preserve what matters in the script: apply the orientation flag before stripping it, convert to a standard colour profile when targeting the web, and keep transparency when the target format supports it.
7. Decide metadata explicitly. Remove location and device data from images that will be published, and keep copyright and caption fields.
8. Run the script on about five varied images first. Check the results for size, sharpness, colour and orientation, and show the user.
9. Run the full batch with `run_command`, then verify the output count equals the input count and list the failures.
10. Report sizes before and after and where the outputs are. Ask the user with `ask_user` before deleting or replacing any original.

## Pitfalls

- Never process in place — a wrong setting applied to the only copy cannot be reversed.
- Do not upscale small images to the target size — enlargement adds blur, not detail.
- Do not save a lossy format repeatedly — each pass degrades the image, so always start from the original.
- Quote file names in the script — spaces and special characters split unquoted names and hit the wrong files.
- Do not strip all metadata by default — copyright and caption fields may be required.
- Check for name collisions when changing format or flattening directories — two sources can map to one output name.
