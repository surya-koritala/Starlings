---
name: title-and-tagline-ideas
description: Brainstorm and shortlist titles or taglines for a piece of work, event or product.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file]
---

# Title and tagline ideas

Produce a broad set of title or tagline candidates for a stated work, then narrow it to a short, reasoned list.

## Procedure

1. Collect the brief with `ask_user` when missing: what is being titled, the audience, the tone, the length limit, and any words that must or must not appear.
2. Read any draft, abstract or description the user points to with `read_file` and list its key nouns, verbs, images and promises.
3. Generate widely across angles, at least five ideas each: literal (says what it is), benefit (what the reader gets), image or metaphor, question, play on words, and a quoted phrase from the work.
4. Write taglines as one sentence under about eight words, each with one idea.
5. Remove candidates that are clichés, hard to say aloud, easily misread, or that promise what the work does not deliver.
6. Check the shortlist for clashes: use `web_search` on each finalist to see if a well-known work or product already uses it.
7. Present five to eight finalists grouped by angle, each with one line on why it works and any clash found.
8. Ask the user with `ask_user` which direction they prefer and do a second round in that direction when asked.
9. Save the list with `write_file` when the user wants a file.

## Pitfalls

- A web search is not a trademark clearance — for a product or company name, legal checks belong to the user and a qualified professional.
- Do not give twenty near-identical variants — range across angles is what helps the user choose.
- Avoid puns that only work in writing — titles are often heard before they are read.
- Do not promise outcomes the work cannot support — misleading titles cost trust.
