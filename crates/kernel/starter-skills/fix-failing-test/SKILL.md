---
name: fix-failing-test
description: Reproduce a failing test, find the root cause, and fix the code or the test with a stated reason.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [edit_file, apply_patch, run_command]
---

# Fix a failing test

Make a failing test pass by fixing its real cause, and say plainly whether the code or the test was wrong.

## Procedure

1. Get the exact failure: the test name, the command, the full error output, and where it fails (locally, in CI, on one platform only). If you only have a summary, find or ask for the full output.
2. Read the guides that exist (CONTRIBUTING.md, AGENTS.md, CLAUDE.md, README) for the test command and any required setup such as environment variables or local services.
3. Reproduce the failure with `run_command`, running only that test. Record the command and its output.
   - If it passes locally, compare the environment: tool versions, environment variables, locale, time zone, test order, parallelism and network access.
   - If it fails only sometimes, run it many times, alone and with its neighbours, to tell randomness from order dependence.
4. Read the test and the code it exercises. Write down what the test expects and what actually happens.
5. Look at what changed recently in the code involved: `git_diff` for uncommitted work, and read-only history queries such as the log of the affected files through `run_command`.
6. Decide which side is wrong:
   - the code is wrong when the test encodes intended behaviour that the code no longer meets;
   - the test is wrong when the intended behaviour changed on purpose, or the test depends on something it should not, such as order, wall-clock time, randomness or a real service;
   - if the intent is unclear, ask the user before changing any assertion.
7. Make the smallest fix with `edit_file` or `apply_patch`. Write one sentence that justifies it, especially when the test changes.
8. Run the failing test again, then the tests of the surrounding module, then the linters the project uses. For a flaky test, run it repeatedly.
9. Re-read the change with `git_diff`. Report the cause, the fix, which side was wrong and why, and the commands you ran.

## Pitfalls

- Never skip, delete or loosen a test only to make it pass — that hides the bug it found.
- Do not add sleeps or retries to a flaky test without finding the race — the race stays in the product.
- Fix one failure at a time when several fail — later failures are often caused by the first.
- Keep unrelated changes out of the fix — mixed changes make it hard to review.
- Do not trust a single passing run of a flaky test — it may pass by chance.
