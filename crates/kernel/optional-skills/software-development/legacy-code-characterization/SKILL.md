---
name: legacy-code-characterization
description: Pin down what untested legacy code does today with characterization tests before changing it.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file, edit_file, run_command]
---

# Legacy code characterization

Capture the current behaviour of code that has no trustworthy tests, so that a later change can be shown to alter only what was meant to change.

## Procedure

1. Fix the boundary of the code to be changed: the functions, classes or commands, and what calls them. Use `grep` to list every caller and `git_status` to confirm a clean starting tree.
2. Read the code with `read_file` and list its inputs and outputs in full: arguments, return values, exceptions, and the hidden ones, such as files, environment variables, the clock, random numbers, global state, the database and the network.
3. Find how the project tests (AGENTS.md, CONTRIBUTING.md, existing test files) and confirm with `run_command` that the test command works before adding anything.
4. Choose the outermost point where the behaviour can be driven and observed without editing the code: a public function, a command-line entry or a request handler.
5. Collect representative inputs: real samples from fixtures or logs with personal data removed, each branch visible in the code, boundary values, empty and malformed input.
6. Write characterization tests with `write_file`. Each one runs an input and asserts the output the code produces now. To learn that output, run the code once and copy the observed value into the assertion, even when it looks wrong.
7. For large outputs, store the observed result as a reference file beside the test and compare against it. Normalise the parts that vary between runs (timestamps, generated identifiers, ordering of unordered collections).
8. Where a hidden input makes the result unrepeatable, introduce the smallest seam with `edit_file`: pass the clock, random source or connection as a parameter that defaults to the current behaviour. Make only changes that are mechanical and obviously safe.
9. Run the tests several times with `run_command` to prove they are stable. Measure coverage of the boundary when a coverage tool exists, and add inputs for the branches still unreached.
10. Check that the tests can fail: change one line of the code under test, see a test fail, and restore the line.
11. Record in the test file what the tests pin and, in a short list, the behaviours that look like bugs. Report that list to the user; do not fix them as part of this task.

## Pitfalls

- Do not assert what the code should do — assert what it does, because existing callers may depend on the odd behaviour.
- Do not fix bugs while characterizing — a fix mixed into the baseline makes later differences impossible to interpret.
- Do not restructure the code to make it testable beyond the smallest seam — unprotected refactoring is the risk these tests exist to remove.
- Never let these tests reach a real database, service or mail gateway — replace the connection at the seam.
- Do not keep reference files that contain secrets or personal data — scrub the samples before saving them.
- Do not trust a test that has never been seen to fail — it may assert nothing.
