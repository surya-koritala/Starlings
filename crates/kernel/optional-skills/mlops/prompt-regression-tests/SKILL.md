---
name: prompt-regression-tests
description: Guard prompts against regressions with fixed test cases run on every prompt or model change.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [create_file, edit_file, run_command]
---

# Prompt regression tests

Keep a set of fixed cases that every prompt, template or model change must pass, so a fix for one behaviour does not silently break another.

## Procedure

1. Find where prompts live with `grep` and `glob`, and move inline prompt strings into versioned template files if the user agrees.
2. Collect cases: each past bug that a prompt change fixed, the main user tasks, and edge cases such as empty input, very long input, other languages and attempts to override instructions.
3. For each case, write the check rather than a golden text: required fields in structured output, phrases that must or must not appear, a format parser that must succeed, or a rubric question for a model grader.
4. Store cases as data files with an identifier, input, checks and the reason the case exists, using `create_file`.
5. Write a runner that renders the template, calls the model with pinned settings, applies the checks and prints failures with the output.
6. Run each case several times when sampling is on, and set a pass threshold per case.
7. Run the suite with `run_command` on the current prompt to confirm it passes, then wire it into the project's test or CI command with `edit_file`.
8. On every change, report which cases changed state, and require the author to read each newly failing output.
9. Add a new case for every bug found in production before fixing the prompt.

## Pitfalls

- Do not assert exact output text — harmless rewording then fails the suite and people learn to ignore it.
- Pin the model version in tests — a provider update can change behaviour without any prompt edit.
- Keep the suite small enough to run on every change — a slow suite gets skipped.
- Mark cost of each run — model calls in CI add up quickly.
- Keep API keys in the CI secret store — never in case files or the runner.
