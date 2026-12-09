---
name: model-ab-rollout
description: Run an online A/B comparison of two model versions with a preset metric, sample size and stop rule.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file, run_command]
---

# Model A/B rollout

Decide between a current model and a candidate with randomised live traffic, using a plan fixed before the data comes in.

## Procedure

1. Write the plan with `write_file` before starting: hypothesis, primary metric, guardrail metrics (latency, errors, complaints), unit of randomisation, minimum effect worth acting on, and decision rule.
2. Compute the needed sample size from the metric's baseline rate and variance and the minimum effect, with a script run through `run_command`; derive the test duration from traffic.
3. Randomise by a stable unit such as user or account, with a deterministic hash, so one user always sees one model.
4. Log for every request the assigned arm, model version, and the outcome events needed for the metrics.
5. Ask the user with `ask_user` to approve the plan and the traffic share before any production change.
6. Run an A/A check or a short ramp first to confirm equal assignment and identical metrics between arms.
7. Check sample-ratio mismatch daily; a split far from the planned ratio means a bug, not a result.
8. Watch guardrails throughout and stop early only for a guardrail breach.
9. At the planned end, compute the effect with a confidence interval per metric and for key segments, and write the decision with its evidence.
10. Roll out the winner through the normal staged rollout, keeping the loser loadable for rollback.

## Pitfalls

- Do not stop when the result first looks significant — repeated peeking inflates false wins.
- Do not change the primary metric after seeing data — the test then confirms whatever happened.
- Watch for novelty and learning effects — run long enough to cover full weekly cycles.
- Never randomise per request when users notice differences — switching models mid-session spoils the outcome.
- Keep both arms on identical infrastructure — latency differences from hardware masquerade as model effects.
