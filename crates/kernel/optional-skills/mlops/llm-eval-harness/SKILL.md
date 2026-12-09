---
name: llm-eval-harness
description: Evaluate a language-model application with test cases, graders and a comparable score per change.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [create_file, run_command]
---

# Language-model application evaluation

Measure an application built on a language model (a prompt, a chain or an agent) so that each change can be judged by its score, not by a few hand-tried examples.

## Procedure

1. Ask the user with `ask_user` which outputs count as good, which failures are unacceptable, and which decision the evaluation will inform.
2. Collect test cases from real usage logs, known failures and hand-written edge cases. Store each with its input, any reference answer and tags for the slice it belongs to.
3. Choose a grader per criterion: exact or structured match where an answer is checkable, code execution for generated code, and a model grader with a written rubric only for open-ended qualities.
4. Write the model-grader rubric as yes or no questions with examples of pass and fail, and pin its model, temperature and prompt.
5. Calibrate the model grader: have the user label thirty to fifty outputs, compare with `run_command`, and revise the rubric until agreement is high.
6. Build the runner with `create_file`: it takes a configuration, runs every case, stores raw outputs, grader verdicts and the grader's reasons per case, and writes a summary.
7. Run several samples per case when the system is not deterministic, and report pass rate with an interval.
8. Run the current version to set a baseline, then each candidate, and compare per slice as well as overall.
9. Read every case that flipped from pass to fail and report them by name.
10. Record cost and latency per run next to quality.

## Pitfalls

- Do not let the system under test also grade itself with the same prompt — it shares its own blind spots.
- Keep a held-out set that is never used while iterating on prompts — otherwise the suite is overfit.
- Treat model-grader scores as estimates — check its reasons on a sample before trusting a gain.
- Store the exact prompt version with each run — an unattributed score cannot guide a decision.
- Never place real user data in a shared suite without consent — test files travel further than logs.
