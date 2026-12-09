---
name: training-run-triage
description: Diagnose a failed, diverging or stalled training run from its logs, config and metrics.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [run_command, write_file]
---

# Training run triage

Find why a training run failed or underperformed, using its own records, before spending compute on another attempt.

## Procedure

1. Collect the run's records: configuration, the launch command, code revision, logs, metric curves and the checkpoint list. Locate them with `glob` and read them with `read_file`.
2. Classify the symptom: crash, out of memory, loss became NaN or infinite, loss not decreasing, training fine but validation poor, or slower than expected.
3. For a crash, read the first error in the log, not the final one, and the lines just before it. Use `grep` for "Error", "Traceback", "Killed" and "out of memory".
4. For out of memory, record the batch size, sequence or image size, precision and model size, and which step failed. A failure at the first step points to configuration; a later one points to a long input or a leak.
5. For NaN or divergence, find the first step where the loss or gradient norm jumped. Check the learning rate and warmup, mixed-precision settings, gradient clipping, and the input batch at that step for bad values.
6. For a flat loss, verify the pipeline by overfitting a tiny subset through `run_command`. If that fails, check that labels match inputs, that parameters are trainable, that the optimizer receives them, and the learning-rate scale.
7. For a gap between training and validation, check for leakage or a preprocessing mismatch between the two splits, then for overfitting and for a distribution difference.
8. For slowness, measure data loading time against compute time per step, and check device utilization.
9. Compare the configuration with the last run that worked using a diff through `run_command`, and list every difference including library versions.
10. State one cause with its evidence, propose the smallest change that tests it, and estimate the cost of that test. Ask the user with `ask_user` before launching any run that uses paid or shared compute.
11. Write a triage note with `write_file`: symptom, evidence, cause, fix and the check that confirms it.

## Pitfalls

- Reproduce on the smallest setup that shows the problem — full runs are a slow and costly way to test a guess.
- Change one setting per test run — several changes make the result impossible to attribute.
- Do not lower the learning rate as a reflex — it hides data and numeric bugs without fixing them.
- Never delete checkpoints or logs of the failed run without approval — they are the evidence and cannot be recreated cheaply.
- Do not trust a metric curve without checking its logging code — averaged or mislabelled curves send triage the wrong way.
