---
name: ab-test-analysis
description: Analyze an experiment's results with validity checks, effect sizes and intervals.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [run_command, write_file]
---

# A/B test analysis

Decide what an experiment showed, after first checking that the experiment itself is valid.

## Procedure

1. Get the design from the user or the experiment's document: hypothesis, primary metric, guardrail metrics, unit of randomization, planned sample size and planned duration.
2. Load the assignment and outcome data in a script written with `write_file` and run with `run_command`. Confirm one row per randomized unit after aggregation.
3. Check sample ratio: compare the observed split between groups with the planned split using a chi-square test. A mismatch means the assignment or logging is broken; stop and report it.
4. Check the groups were comparable before the test on pre-period metrics, and that no unit appears in both groups.
5. Check the test ran its planned duration and covers whole weeks, so weekday effects are balanced.
6. Compute the primary metric per group, the absolute and relative difference, and a 95 percent confidence interval. Use a test suited to the metric: proportions for rates, a t-test or bootstrap for means, and a method that handles the ratio for ratio metrics.
7. Analyze at the unit of randomization. When events are analyzed but users were randomized, aggregate to users or use clustered errors.
8. Compute guardrail metrics the same way and flag any that moved in the harmful direction.
9. Report segments only when they were planned in advance, and label any others as exploratory.
10. Write the result: validity checks and their outcome, effect with interval, guardrails, the practical size of the effect against the minimum that matters, and a recommendation of ship, do not ship or inconclusive.

## Pitfalls

- Do not stop the test when it first looks significant — repeated peeking inflates false positives unless a sequential method was planned.
- Never interpret results after a failed sample-ratio check — the groups are no longer comparable.
- Do not hunt through segments or metrics for a win — some differences appear significant by chance alone.
- Report the interval, not only the p-value — significance says nothing about how large the effect is.
- Call an underpowered null result inconclusive — failing to detect an effect is not evidence of no effect.
- Keep the analysis script with the report — a result nobody can rerun cannot be trusted or audited.
