---
name: experiment-tracking
description: Set up experiment tracking so every run's config, code, data, metrics and artifacts are recorded.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [create_file, edit_file, run_command]
---

# Experiment tracking

Make every training or evaluation run traceable, so any result can be tied to the exact code, data and settings that produced it.

## Procedure

1. Check with `grep` and `glob` whether the project already uses a tracking tool or a results directory convention, and extend it instead of adding a second one.
2. Agree with the user via `ask_user` on where records live (a hosted tracker, a self-hosted server or plain files) and who may read them.
3. Define what every run records: a unique run identifier, code revision and whether the tree was dirty, full resolved configuration, data version and checksum, environment and package versions, hardware, seed, and start and end times.
4. Add logging at run start with `edit_file`, so the configuration and environment are saved before training begins.
5. Log metrics at a fixed step interval with consistent names and units, plus final summary metrics.
6. Save artifacts: checkpoints with their step, evaluation outputs and plots, linked to the run identifier.
7. Add tags or a group field for the question the run answers, so related runs can be compared.
8. Write a small comparison script with `create_file` that lists runs with their key settings and metrics as a table.
9. Run one short job through `run_command` and confirm that the record is complete and the run can be reproduced from it.
10. Document the conventions in the project's existing README or guide.

## Pitfalls

- Record the resolved configuration, not just the file name — defaults and overrides change between runs.
- Refuse to log from a dirty tree silently — record a diff or block it, or the run cannot be reproduced.
- Keep secrets out of logged configuration — tracker pages are widely shared.
- Do not delete failed runs — they show what was ruled out.
- Use one metric name per quantity — renamed metrics break every later comparison.
