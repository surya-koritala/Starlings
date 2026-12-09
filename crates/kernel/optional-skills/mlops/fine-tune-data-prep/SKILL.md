---
name: fine-tune-data-prep
description: Prepare a clean, deduplicated, correctly formatted dataset for supervised fine-tuning.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [run_command, create_file]
---

# Fine-tuning data preparation

Turn raw examples into a training file the trainer accepts, with leakage, duplicates and bad records removed and every filter recorded.

## Procedure

1. Ask the user with `ask_user` what behaviour the fine-tune should teach, which base model and trainer will consume the data, and what the evaluation set is.
2. Read the trainer's expected record format (chat turns, prompt and completion, or plain text) from its documentation with `web_fetch` or the project's code with `read_file`.
3. Inventory the raw sources with `glob` and record for each one its origin, licence and count of records.
4. Write a conversion script with `create_file` that maps every source into the target format and writes rejected records, with the reason, to a separate file.
5. Normalise text: consistent encoding, whitespace and line endings, and the exact chat template the base model expects, including its special tokens.
6. Remove exact duplicates by hash and near duplicates by normalised text or a shingle similarity, and keep a count of each.
7. Remove any example that overlaps the evaluation set, matching on normalised prompts, with a script run through `run_command`.
8. Filter for quality: empty or truncated answers, wrong language, answers that contradict the instruction, and records over the model's context length after tokenisation.
9. Scan for personal data and secrets with pattern searches and remove or mask them; report what was found to the user.
10. Report the length distribution in tokens, label or task mix, and per-source counts before and after each filter.
11. Split into train and validation by group (author, document or conversation), not by row, and save each with a checksum.
12. Read twenty random final records by eye and fix the script for any defect found, then re-run it end to end.

## Pitfalls

- Tokenise with the base model's own tokenizer — character counts misjudge truncation.
- Never edit the output file by hand — fixes that are not in the script vanish on the next rebuild.
- Do not let the evaluation prompts leak into training — the score then measures memory, not skill.
- Keep the rejected-records file — it is the only evidence that a filter is not throwing away good data.
- Check the licence of every source before training — a model inherits the obligations of its data.
