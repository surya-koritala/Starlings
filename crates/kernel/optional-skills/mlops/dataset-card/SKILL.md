---
name: dataset-card
description: Write a dataset card covering origin, contents, splits, licence, limits and intended use.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file, run_command]
---

# Dataset card

Document a dataset so that someone who has never seen it can decide whether it is fit and permitted for their use.

## Procedure

1. Check for an existing card or README with `glob` and `read_file`, and follow the template the project or hosting platform already uses.
2. Establish origin from the files and the user: who collected the data, when, from where, by what method, and what selection or filtering was applied.
3. Describe the contents from the data itself. Run a small script through `run_command` to get the number of examples, the fields with types, size on disk, languages or modalities, and label distributions.
4. Document the splits: sizes, how they were made, whether the split is random or grouped, and a check that no example appears in more than one.
5. Describe annotation: who labelled, with what instructions, how disagreement was resolved, and any agreement measure.
6. State the licence and terms of the data and of its upstream sources, quoting the licence name from the source. Write "unknown" when no licence can be found and flag it to the user.
7. Check for personal or sensitive data with pattern searches through `grep` on samples, and state what was found, how it was handled and what consent covers.
8. List known limitations and biases: coverage gaps, skewed groups, noisy labels, time period, duplicates.
9. State intended uses and uses the dataset is not suited to.
10. Add maintenance facts: version, checksum, contact, how to report errors, and a citation.
11. Write the card with `write_file` and have the user confirm the origin, licence and consent sections with `ask_user`.

## Pitfalls

- Derive statistics from the data, not from memory or an old document — stale numbers make the card wrong on first use.
- Never guess a licence — a wrong licence statement exposes every later user to legal risk.
- Do not paste real personal records as examples — the card is more public than the data.
- Write limitations as specific facts, not general cautions — "no examples after a given year" is usable and "may contain bias" is not.
- Update the card with every data version — a card that describes a different version misleads.
