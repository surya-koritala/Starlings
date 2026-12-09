---
name: compare-options
description: Compare options in a decision table of stated criteria and sourced facts, then recommend one.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: []
---

# Compare options

Turn a choice between several options into a table the user can check, and a recommendation that names what it gives up.

## Procedure

1. Write the decision in one sentence and list the options. Ask with `ask_user` when an obvious option is missing or the decision is unclear.
2. Get the criteria from the user: what matters, any hard limits (budget, deadline, compatibility), and which criteria weigh most. Propose criteria only when the user has none, and have them confirm the list.
3. Split criteria into must-haves, which eliminate an option, and preferences, which rank the rest.
4. Collect one fact per option per criterion. Use `web_search` to find the primary source (official documentation, a price page, a specification) and `web_fetch` to read it; use `read_file` and `grep` for facts that live in the user's own files.
5. Record each fact with its source and the version or date it applies to. Write "not found" in a cell with no source instead of an estimate.
6. Use the same unit and the same conditions across a row, such as price per month at the same usage level.
7. Remove options that fail a must-have and say which one they failed.
8. Build the table with options as columns and criteria as rows, the heaviest criteria first.
9. Recommend one option. Name the criteria it wins on, the criteria it loses on, and the condition under which the runner-up would be the better choice.
10. List the cells that are uncertain or missing and how each could change the result.

## Pitfalls

- Fix the criteria before collecting facts — criteria chosen after the facts tend to justify a favourite.
- Do not add up weighted scores to hide a failed must-have — a high total cannot repair a deal-breaker.
- Never fill a cell from memory or a search snippet — prices, limits and features change and the table will be trusted.
- Keep vendor claims labelled as vendor claims — marketing pages measure under their best conditions.
- Leave the decision to the user — the recommendation is input and they own the consequences.
