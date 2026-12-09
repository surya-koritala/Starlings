---
name: agent-trace-review
description: Review an AI agent's run traces to find failure patterns and turn them into fixes and tests.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file, create_file]
---

# Agent trace review

Read the step-by-step records of an agent's runs to find why it failed or wasted effort, and turn each pattern into a concrete fix and a regression test.

## Procedure

1. Ask the user with `ask_user` which runs to review: failed ones, slow or costly ones, and a random sample of successes for contrast.
2. Read each trace with `read_file`: the task, each model turn, tool calls with arguments, tool results and the final answer.
3. For each run, mark the first step where it went wrong, not the last, and describe it in one sentence.
4. Classify the cause: misread task, wrong tool, bad arguments, ignored tool error, missing information, looping, stopped too early, claimed success without checking, or followed injected instructions.
5. Count each class across runs and note cost and step counts per class.
6. For the top classes, propose a fix at the right layer: task prompt, tool description, tool error message, guardrail, or a new tool.
7. Turn representative failures into test cases with `create_file`, with a check that defines success.
8. Write findings with `write_file`: classes with counts, an example trace excerpt each, proposed fixes and the new tests.
9. After a fix, rerun the tests and compare against the same cases.

## Pitfalls

- Do not read only failures — successes show whether a fix would break working behaviour.
- Find the first error — later errors are often consequences.
- Do not trust the agent's own summary — compare it with the tool results.
- Redact personal data and secrets from excerpts — traces contain whatever the agent saw.
