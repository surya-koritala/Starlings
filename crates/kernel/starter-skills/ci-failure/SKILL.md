---
name: ci-failure
description: Diagnose a failing CI job from its logs, reproduce it locally, and fix the cause, not the symptom.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [edit_file, apply_patch, run_command]
---

# CI failure

Find out why a CI job failed and fix the underlying cause.

## Procedure

1. Get the failing job's full log, not only the summary. Use `web_fetch` for a public log page, or ask the user to share the log. Note the job name, the failed step, the commit, and the runner's operating system and tool versions.
2. Find the first real error. Later errors are often consequences of it. Look for the first failing command, the first error line, and the names of failed tests.
3. Read the CI configuration for that job: the exact commands, environment variables, caches, matrix values and services it uses.
4. Classify the failure:
   - a code or test failure caused by the change;
   - an environment difference such as tool versions, operating system, locale, time zone, file-name case sensitivity or a missing service;
   - a flaky test or a timing problem;
   - an infrastructure problem unrelated to the change, such as a network outage, a rate limit or a full disk.
5. Reproduce it locally with `run_command`, using the same commands, options and environment variables as the job. If it passes locally, remove the differences one at a time until it fails.
6. Fix the cause with `edit_file` or `apply_patch`. If the cause is in the CI configuration, change it with the same care as code.
7. Run the job's commands locally again, then the related tests and linters. Re-read the change with `git_diff`.
8. Report the failed step, the cause, the evidence, the fix, and how to confirm it in CI. For an infrastructure problem, say so and suggest a rerun instead of a code change.

## Pitfalls

- Do not disable a check, skip a test or mark a job as allowed to fail to get a green build — the problem ships anyway.
- Do not rerun a job again and again hoping it passes — first find out whether it is flaky and why.
- Do not raise a timeout without knowing why the step got slower — it hides a regression.
- Never print secrets in CI logs while debugging — those logs are often visible to many people.
- Say so when you change a pinned tool version in CI — a silent change can hide a real incompatibility.
