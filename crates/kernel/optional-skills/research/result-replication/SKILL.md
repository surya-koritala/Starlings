---
name: result-replication
description: Attempt to reproduce a published result from its paper, code and data, and report differences.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [run_command, write_file, create_file]
---

# Result replication

Try to reproduce a published number or figure, and report precisely what matched, what did not, and why.

## Procedure

1. Fix the target with the user via `ask_user`: the exact table, figure or claim, and what counts as a match (exact, within a tolerance, or same conclusion).
2. Read the paper, appendix and any errata with `web_fetch`, and write down every detail of data, preprocessing, model, settings and evaluation.
3. Find the authors' code and data release, and note its version and whether it matches the paper's version.
4. Set up an isolated environment with the stated library versions through `run_command`, and record what had to differ.
5. Run the released code first as is. Record exact outputs, seeds and hardware.
6. If no code exists, write a minimal implementation with `create_file` from the paper, and list each detail that had to be guessed.
7. Run several seeds and report mean and spread, since single runs of the original may have been lucky.
8. Compare with the reported number; when it differs, test the most likely causes one at a time: data version, preprocessing, evaluation script, hyperparameters, hardware nondeterminism.
9. Write the report with `write_file`: target, setup, every deviation from the paper, results against reported values, and a verdict of reproduced, partly reproduced or not reproduced.

## Pitfalls

- Do not tune until the number matches — that reproduces the number, not the method.
- Separate "not reproduced" from "could not run" — missing data or code is a different finding.
- Report all runs, not the best — selection is what replication is meant to remove.
- Contact authors through the user, politely and with specifics — undocumented details are often in their heads.
- Stop paid compute when runs finish — ask the user before deleting any instance.
