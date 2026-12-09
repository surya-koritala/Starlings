---
name: thread-from-article
description: Turn an article into a short post thread that keeps its facts, order and attribution intact.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file, run_command]
---

# Thread from article

Rewrite an article as a sequence of posts that a reader can follow without the article, and that says nothing the article does not.

## Procedure

1. Read the article in full with `read_file` or `web_fetch`. Confirm with the user the platform, its character limit, and the tone of their account.
2. Write the article's main claim in one sentence and list the three to six points that support it.
3. Decide the thread length from the points, one idea per post. Shorter is better; cut points before squeezing them.
4. Write the opening post so it states the claim or the most surprising fact directly and gives a reason to read on.
5. Write one post per point. Each must make sense if seen alone, with its own subject and no dangling "this" or "it".
6. Copy numbers, names and quotations exactly from the article, and keep any qualification that limits a claim.
7. Close with the takeaway and the link to the article, crediting the author and publication when the user is not the author.
8. Count the characters of every post with a short command through `run_command` and keep each under the limit, leaving room for the link.
9. Describe any image or chart suggested for a post, and add alternative text for it.
10. Write the thread to a file with `write_file`, numbered, and give it to the user. The user posts it.

## Pitfalls

- Never post or schedule on the user's account without explicit approval — public posts carry their name and cannot be fully recalled.
- Do not sharpen a claim beyond what the article says — a thread travels further than its source and errors travel with it.
- Do not open with bait the thread does not deliver — readers punish it and the account loses trust.
- Credit the source and link it — reusing someone's reporting or ideas without credit is plagiarism.
- Keep quotations short — long excerpts of someone else's article breach copyright.
- Avoid a wall of tags and mentions — they read as spam and reduce reach.
