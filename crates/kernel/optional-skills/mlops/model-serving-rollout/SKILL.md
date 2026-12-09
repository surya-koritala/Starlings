---
name: model-serving-rollout
description: Roll a new model version into serving in stages with health checks and a ready rollback.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [run_command, write_file]
---

# Model serving rollout

Move a new model version into production serving gradually, with each stage gated on measured health and a rollback that can run in one step.

## Procedure

1. Read the serving configuration and deployment scripts with `read_file`, and the project's release guide if one exists.
2. Confirm the candidate passed offline evaluation, and record its artifact identifier, checksum and the evaluation run it came from.
3. Write a rollout plan with `write_file`: stages (shadow, small canary, larger share, full), the share of traffic at each, how long each lasts, and the metrics that gate it.
4. Define gate metrics with thresholds: error rate, latency percentiles, memory, output-quality proxies and business metrics; compare against the current version at the same time, not a past period.
5. Prepare and test the rollback command in a staging environment through `run_command`, and write it into the plan.
6. Load the model in staging and run a smoke test of representative requests, including the largest inputs and malformed ones.
7. Ask the user with `ask_user` to approve the plan and each production stage; never change production traffic without that approval.
8. At each stage, watch the gate metrics for the full stage time and write the observed numbers into the plan.
9. Roll back at once on any threshold breach, then report the evidence to the user.
10. After full rollout, keep the previous version loadable until the agreed retirement time, then ask the user before removing it.

## Pitfalls

- Do not gate on averages only — tail latency and rare errors are where new models fail.
- Warm the model before it takes traffic — cold-start latency triggers false alarms or real timeouts.
- Match the serving preprocessing to training exactly — a mismatched tokenizer or feature version fails silently.
- Never delete the previous version during the rollout — rollback then becomes a rebuild.
- Keep the stage timings even when metrics look good early — some failures need volume or time of day to appear.
