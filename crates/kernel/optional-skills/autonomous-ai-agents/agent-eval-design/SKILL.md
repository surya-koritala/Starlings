---
name: agent-eval-design
description: Design an evaluation for an agent with realistic tasks, checkable outcomes and repeated trials.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file, create_file, run_command]
---

# Agent evaluation design

Build an evaluation that measures whether an agent completes real tasks, with grading that checks outcomes and scores that can be trusted.

## Procedure

1. State what the evaluation decides, such as whether a new prompt, tool or model ships, and the measure and margin that decide it.
2. Collect tasks from real use: requests users actually made, past failures and tasks at the edge of what the agent should do. Include tasks where the right behaviour is to ask or to refuse.
3. Write each task as a file with `create_file`: the starting state (files, data, tool fixtures), the instruction as a user would give it, and the success criteria.
4. Make success checkable from the end state: a test passes, a file has the right content, a record exists. Grade the outcome, not the path taken.
5. Use a model as grader only where no programmatic check exists. Give it a rubric with explicit criteria, and validate it against human labels on a sample.
6. Isolate every run: a fresh environment and state per trial, no network or stubbed services where possible, and no credentials to real systems.
7. Set limits per trial for steps, time and cost, and record a limit hit as a failure with its own label.
8. Run each task several times with `run_command`, since agent runs vary, and report the pass rate with a confidence interval.
9. Save the full transcript, tool calls, final state and grader output for every trial.
10. Read a sample of passes and failures by hand. Confirm passes are real and classify failures by cause: task ambiguity, grader error, tool fault or agent error.
11. Write the report with `write_file`: pass rates overall and by task group, cost and time per task, the failure classes, and a comparison with the baseline on the same tasks.

## Pitfalls

- Do not grade by matching the exact steps or wording — valid solutions differ and such grading punishes better ones.
- Check that every task is solvable and unambiguous by solving it yourself — a broken task measures nothing.
- Never run trials against real accounts or production systems — an agent under test will do unexpected things.
- Keep evaluation tasks out of prompts and examples — leaked tasks inflate the score.
- Do not report a single run — variance between runs is often larger than the change being measured.
- Read transcripts, not only scores — graders fail silently and a wrong grader gives a confident wrong number.
