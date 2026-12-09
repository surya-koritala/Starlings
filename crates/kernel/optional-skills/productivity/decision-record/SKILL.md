---
name: decision-record
description: Write a decision record with context, options, the choice, its reasons and review triggers.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file, create_file]
---

# Decision record

Capture an important decision so that people who join later understand what was decided, why, and when it should be reconsidered.

## Procedure

1. Look for an existing decision log or template with `glob` and `read_file`, and follow its numbering and format.
2. Ask the user with `ask_user` for the decision, who made it, and its status: proposed, accepted, or superseded.
3. Write the context: the problem, constraints, and forces at play, in a few sentences without hindsight.
4. List the options considered, including doing nothing, with the main benefits and costs of each.
5. State the decision in one sentence, then the reasons that made it win, linked to the context.
6. List consequences: what becomes easier, what becomes harder, and what follow-up work it creates.
7. Add review triggers: specific conditions that should reopen the decision, such as a cost threshold or a scale change.
8. Link related records, documents and discussions.
9. Save the record with `create_file` in the log's folder, and update an index if one exists with `write_file`.

## Pitfalls

- Record rejected options — without them, the same debate starts again.
- Do not rewrite an accepted record later — write a new one that supersedes it, so history stays true.
- Keep it short — a record nobody reads explains nothing.
- Name who decided — ownership matters when the decision is reviewed.
- Decisions on legal, financial or safety matters belong to the user and a qualified professional — the record documents, it does not advise.
