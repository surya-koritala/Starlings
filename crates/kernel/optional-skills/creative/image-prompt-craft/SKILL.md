---
name: image-prompt-craft
description: Write and refine prompts for an image generation model from a visual idea or brief.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file]
---

# Image prompt craft

Turn a visual idea into prompts an image model can follow, and improve them from the results the user reports.

## Procedure

1. Ask with `ask_user` which image tool will be used, the purpose of the image, the aspect ratio, and any style or brand constraints.
2. Describe the image in layers: subject and action, setting, composition and camera angle, lighting, colour palette, medium or style, and mood.
3. Put the most important elements first and keep each prompt to one scene.
4. Write a negative or "avoid" list only if the tool supports it: unwanted objects, text artefacts, extra limbs.
5. Give three variants that differ in one dimension each (composition, lighting, or style) so results can be compared.
6. When the user reports results, change one element at a time and note what each change did.
7. Save the final prompts and the notes with `write_file` when asked.

## Pitfalls

- Do not ask for images of real private people or that imitate a living artist's distinctive style by name — it raises consent and rights problems.
- Avoid prompts for misleading images of real events or public figures — generated images can be passed off as real.
- Ask for text in the image only when needed — many models render lettering poorly.
- Check the tool's content and licence terms for commercial use — the decision on use rights belongs to the user.
