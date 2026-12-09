---
name: edit-prose
description: Edit a text for clarity, structure and correctness while keeping the author's voice and meaning.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [edit_file, write_file]
---

# Edit prose

Improve a piece of writing at the level the author asked for, showing what changed and why.

## Procedure

1. Ask the user with `ask_user` for the level of edit: structural (order and argument), line (sentences and flow) or proofreading (errors only), and for the audience, purpose and any style guide.
2. Read the whole text with `read_file` before changing anything. Write its main point in one sentence; if you cannot, report that first.
3. Keep the original. Work on a copy made with `write_file`, or present changes as suggestions.
4. For a structural edit, outline the text as it stands, one line per paragraph. Propose reordering, cuts and gaps to fill, and get approval before rewriting.
5. For a line edit, go paragraph by paragraph: put the main point first, make the actor the subject, replace abstract nouns with verbs, cut words that add nothing, and split sentences that carry two ideas.
6. Check consistency: terms, names, tense, person, spelling variety, numbers and units, capitalization and heading style.
7. Proofread last: spelling, grammar, punctuation, repeated words, and broken references or links.
8. Verify nothing factual changed: compare names, numbers, dates and quotations with the original.
9. Apply the edits with `edit_file` and give the user a summary of the kinds of change made, with examples.
10. List separately the queries only the author can answer, such as an unclear claim or a missing source.

## Pitfalls

- Stay at the level requested — rewriting a text sent for proofreading replaces the author's work.
- Preserve the author's voice — an edit that sounds like the editor has failed.
- Never change the meaning to improve a sentence — ask when the meaning is unclear.
- Do not alter quotations — quoted words belong to their speaker and must match the source.
- Do not introduce facts or claims — an editor's addition is unsourced and the author is accountable for it.
- Do structural work before sentence work — polished sentences in a paragraph that will be cut are wasted effort.
