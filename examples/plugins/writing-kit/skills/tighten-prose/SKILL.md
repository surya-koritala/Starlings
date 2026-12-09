---
name: tighten-prose
description: Shorten a piece of prose without losing any of its claims.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [read_file, write_file]
---

# Tighten prose

## Procedure

1. Read the text and list its claims, one line each, before editing anything.
2. Cut words that carry no claim: hedges, throat-clearing openings, repeated summaries.
3. Prefer one concrete verb to a noun phrase ("decide", not "make a decision").
4. Split sentences longer than about 30 words.
5. Check the list from step 1 against the new text; restore any claim that was lost.
6. Report the word count before and after.

## Pitfalls

- Do not change numbers, names or quotations: they are claims, and a shorter wrong text is worse than a long right one.
- Keep the author's terms; swapping a defined term for a synonym changes the meaning for a careful reader.
