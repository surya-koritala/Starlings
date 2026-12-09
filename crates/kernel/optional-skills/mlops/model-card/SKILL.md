---
name: model-card
description: Write a model card covering purpose, training data, evaluation, limits, risks and intended use.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file, run_command]
---

# Model card

Document a trained model so that someone deciding whether to use it can see what it does, how well, on what data, and where it fails.

## Procedure

1. Look for an existing card or the hosting platform's template with `glob` and `read_file`, and follow it.
2. State the model's identity: name, version, architecture, size, base model if fine-tuned, owner and licence.
3. Describe intended use and users, and uses it is not suited to, with concrete examples of each.
4. Summarise training data with links to its dataset cards: sources, size, time range, languages and known gaps.
5. Describe the training procedure briefly: objective, key hyperparameters, compute used, and code revision.
6. Report evaluation from the actual result files, read with `read_file` or a script run with `run_command`: datasets, metrics, scores with intervals, and baselines.
7. Report results per slice that matters (language, group, input type) and state plainly where performance drops.
8. List limitations, known failure modes and risks, with mitigations the deployer should apply.
9. Add usage instructions: input format, a minimal loading and inference example, hardware needs and expected latency.
10. Write the card with `write_file` and ask the user with `ask_user` to confirm the licence, intended-use and risk sections.

## Pitfalls

- Copy numbers from result files, never from memory — a card's scores must match a reproducible run.
- Do not present only the best slice — selective reporting is the main way cards mislead.
- Write limitations as specific findings — "may make mistakes" tells the reader nothing.
- Update the card with each model version — scores from a previous version mislead.
- For models used in health, legal or financial settings, state that decisions belong to the user and a qualified professional — the card is not a certification.
