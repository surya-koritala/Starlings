---
name: write-tests
description: Add or extend automated tests for a change, matching the project's existing test style.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [edit_file, write_file, apply_patch, run_command]
---

# Write tests

Add tests that pin down the behaviour of a change, written the way this project already writes tests.

## Procedure

1. Read the guides that exist (CONTRIBUTING.md, AGENTS.md, CLAUDE.md, README) for how tests are organized and run. Note the exact test command, including any setup it needs.
2. Find the existing tests closest to the code under change with `grep` and `glob`. Read two or three of them fully. Copy their layout, naming, fixtures, helpers and assertion style.
3. Decide where the new tests go: beside the code or in the test directory, whichever neighbouring tests use. Extend an existing test file before creating a new one.
4. List the cases before writing any code:
   - the main expected behaviour;
   - boundaries such as empty, zero, one, maximum, very long or non-ASCII input;
   - error paths and invalid input;
   - the specific bug or requirement that prompted the change.
5. Write each test to check one behaviour, with a name that states that behaviour. Use `edit_file` or `apply_patch` for existing files and `write_file` only for a new file.
6. Run only the new tests with `run_command` and confirm they pass.
7. Confirm each new test can fail: break the code path it covers for a moment, run the test, see it fail, then restore the code and check with `git_diff` that the restore is exact.
8. Run the wider test suite for the affected module, then the formatter and linters the project applies to test code.
9. Re-read the whole change with `git_diff`. Remove debug output, commented-out code and unused helpers.

## Pitfalls

- Test behaviour, not implementation details — tests tied to internals break on every refactor.
- Use real collaborators when they are cheap and fast — heavy mocking ends up testing the mocks.
- Keep tests deterministic: fix random seeds, inject time, avoid real network calls — flaky tests get ignored.
- Never weaken or delete an existing assertion to make a new test pass — that hides a regression.
- Do not add a new test framework or helper library without asking — the project already chose its tools.
- Run the narrowest test first — a full suite is slow and hides which test failed.
- Keep test data small and next to the test unless the project stores fixtures elsewhere — large fixtures hide what matters.
