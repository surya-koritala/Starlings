---
name: model-evaluation-harness
description: Build a repeatable evaluation harness with fixed data, pinned settings, baselines and saved outputs.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [run_command, write_file, create_file]
---

# Model evaluation harness

Build an evaluation that gives the same score for the same model every run, so a change in score means a change in the model.

## Procedure

1. Write down what the evaluation decides, such as whether a new checkpoint replaces the current one, and the metric and threshold that decide it.
2. Read the project's convention files (AGENTS.md, CLAUDE.md, CONTRIBUTING.md) and look with `glob` and `grep` for existing evaluation code to extend before writing new code.
3. Freeze the evaluation set: store it at a fixed path with a version and a checksum, and confirm with a script that it shares no examples with the training data.
4. Pin everything that affects the score: random seeds, decoding or inference settings, preprocessing, prompt templates, batch size where it matters, and library versions.
5. Write the harness with `create_file` as a command that takes a model identifier and a configuration file, and writes per-example outputs and scores to a run directory.
6. Implement metrics as separate, unit-tested functions. Test each on a few hand-computed cases with `write_file`.
7. Add baselines: a trivial one (majority class, copy the input, random) and the current production model.
8. Report a confidence interval, by bootstrap over examples or by repeated seeds, with every aggregate score.
9. Run the harness twice on the same model with `run_command` and confirm identical scores. Find the source of any difference before using it.
10. Write a results file per run: model identifier, data version and checksum, configuration, code revision, scores with intervals, and breakdowns by the slices that matter.
11. Document the one command that reproduces a run.

## Pitfalls

- Never tune on the test set — once choices are made against it, its score no longer estimates real performance.
- Save per-example outputs, not only aggregates — failures can only be diagnosed from individual cases.
- Do not compare scores across different data versions or settings — the difference may come from the harness.
- Treat a difference inside the confidence interval as no difference — noise is the usual cause of small gains.
- Check a sample of outputs by eye — a metric can be high while the outputs are wrong in a way it does not measure.
- Keep credentials for model endpoints in the environment, never in configuration files — run directories get shared.
