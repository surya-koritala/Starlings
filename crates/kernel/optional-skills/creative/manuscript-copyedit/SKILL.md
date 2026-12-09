---
name: manuscript-copyedit
description: Copyedit a manuscript for consistency, grammar and style, with a style sheet and tracked changes.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [run_command, write_file]
---

# Manuscript copyedit

Correct the mechanics of a long text (grammar, spelling, consistency, style) while leaving the author's voice and content alone.

## Procedure

1. Ask with `ask_user` for the style guide or house style, the variety of English, and how changes should be shown (suggested changes, a list, or a marked-up copy).
2. Read the manuscript with `read_file` in sections and start a style sheet: spellings of names and invented terms, hyphenation, capitalization, number style, and date style.
3. Use `grep` or a small script run with `run_command` to find inconsistent variants across the whole text (for example two spellings of one name).
4. Edit for grammar, punctuation, agreement and clear reference; fix typos and repeated words.
5. Check consistency of facts inside the text: names, ages, timelines, chapter titles against the contents list.
6. Query, do not change, anything that touches meaning, factual accuracy or voice: write a short query to the author instead.
7. Deliver a copy with changes marked (a diff from `run_command` with `diff`, or a marked-up file written with `write_file`), the style sheet, and the query list.

## Pitfalls

- Do not rewrite style or content in a copyedit — that is a different job and the author did not ask for it.
- Never overwrite the original file — the author must be able to accept or reject each change.
- Respect deliberate dialect and fragments in fiction — they are choices, not errors.
- Record every decision in the style sheet — later chapters must follow earlier choices.
