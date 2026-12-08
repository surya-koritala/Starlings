---
name: debug-issue
description: Debug a problem from its symptom to a confirmed cause, then fix it and add a regression test.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [edit_file, write_file, apply_patch, run_command]
---

# Debug an issue

Work from a symptom to a confirmed cause before changing code. Guessed fixes waste time and hide the real fault.

## Procedure

1. Write down the symptom precisely: what happens, what was expected, the exact error text, and the inputs or steps that trigger it.
2. Reproduce it. Find the smallest command, input or test that shows the problem and run it with `run_command`. If you cannot reproduce it, gather more facts (versions, configuration, environment, logs) and ask the user for what is missing.
3. Turn the reproduction into a failing automated test when the project has a test suite. Follow the style of nearby tests, and add to an existing test file before creating one with `write_file`.
4. Narrow the location:
   - read the stack trace from the deepest frame that is inside the project's own code;
   - use `grep` to find where the error message or the bad value is produced;
   - shrink the input, configuration or code path until removing one more piece makes the problem disappear;
   - for a regression, compare with the last known good version to find the change that introduced it.
5. State one hypothesis that explains every observed fact. Write it down.
6. Confirm the hypothesis with a direct check: a targeted log line, an assertion, a debugger session or a minimal script. A hypothesis that fits only some of the facts is not confirmed.
7. Fix the cause with `edit_file` or `apply_patch`. Keep the change as small as the cause allows.
8. Remove temporary logging, scripts and debug code.
9. Run the reproduction test, then the module's test suite, then the project's linters.
10. Re-read the change with `git_diff`. Report the symptom, the cause, the evidence that confirmed it, the fix and the regression test.

## Pitfalls

- Change one thing at a time — two changes at once make the result impossible to attribute.
- Fix the source of a bad value, not the place where it crashes — a guard at the crash site leaves the fault in place.
- Do not treat "it works now" as proof — rerun the original reproduction and the new test.
- Keep a short log of what you tried and what happened — it stops you repeating dead ends.
- Never log secrets, tokens or personal data while debugging — logs are often shared and kept.
- Ask before running anything that changes shared state such as a database or a remote service — debugging must not cause a second incident.
