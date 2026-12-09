---
name: model-drift-monitoring
description: Monitor a deployed model for input drift, output drift and quality decline, with useful alerts.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [create_file, run_command, schedule_job]
---

# Model drift monitoring

Detect when production inputs or a model's behaviour move away from what it was trained and evaluated on, before users notice.

## Procedure

1. Ask the user with `ask_user` which failures matter most, where prediction logs live, and whether delayed true labels ever arrive.
2. Choose a reference window: the training or validation data, or a stable period of production traffic.
3. Pick monitored signals: input feature distributions, missing-value rates, input length or embedding statistics for text, prediction distribution and confidence, and quality metrics when labels arrive.
4. Pick a drift measure per signal type, such as population stability or a two-sample test for numeric features and frequency change for categories, with distance on embeddings for unstructured inputs.
5. Write the monitoring job with `create_file`: read a window of logs, compute each signal against the reference, write results to a table, and emit alerts above thresholds.
6. Set thresholds from the historic variation between normal windows, not from textbook defaults, by running the job on past data with `run_command`.
7. Slice results by important segments such as region, client or product, since drift often hides in one segment.
8. Schedule the job with `schedule_job` at a frequency matched to traffic volume.
9. Write a runbook entry for each alert: how to check if it is real, and the options (no action, recalibrate, retrain, roll back).

## Pitfalls

- Do not alert on statistical significance alone — at high volume every tiny shift is significant.
- Watch for data-pipeline breaks first — a broken feature looks like drift and needs a fix, not a retrain.
- Do not retrain automatically on drift — new data may carry the very problem that caused the shift.
- Remember that input drift does not imply quality loss — confirm with labels or spot checks before acting.
- Log predictions with model version — otherwise a rollout looks like drift.
