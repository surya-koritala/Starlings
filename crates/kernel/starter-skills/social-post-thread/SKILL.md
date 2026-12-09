---
name: social-post-thread
description: Draft a social media post or thread for a named platform and audience, and post only after approval.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file]
---

# Draft a social post or thread

Write a post or multi-part thread that fits one platform's format and the user's voice, then hand it over for approval.

## Procedure

1. Ask the user with `ask_user` for the platform, the message or source material, the audience, the goal (inform, invite, announce), any link, and whether a single post or a thread is wanted.
2. Use `memory_query` for the user's voice, usual hashtags and things they never post about.
3. Note the platform's limits: characters per post, how links and images display, and how threads are read.
4. Write the opening post to stand alone: the main point or hook in the first line, no throat-clearing.
5. For a thread, give each post one idea, keep them in a logical order, and end with a clear close or call to action. Number the parts only if the platform's readers expect it.
6. Add at most two or three relevant hashtags and any mentions the user named. Write alt text for every image.
7. Check facts, names, numbers and links against the source; mark anything unverified in square brackets.
8. Present the draft with each post's character count. Save it with `write_file` when asked.
9. Do not post. When a posting tool is available and the user wants it used, show the exact final text and get explicit approval with `ask_user` first.

## Pitfalls

- Never post, reply or schedule without approval of the exact text — public posts are copied quickly and cannot be fully removed.
- Do not tag people or brands the user did not name — unwanted mentions annoy and can look like spam.
- Do not invent statistics or quotes — false claims spread and damage the user's credibility.
- Keep private information out of the post — screenshots and personal details are hard to retract.
