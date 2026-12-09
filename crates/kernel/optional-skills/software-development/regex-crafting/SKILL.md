---
name: regex-crafting
description: Build a regular expression from examples, test it on matching and non-matching cases, document it.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file, run_command, edit_file]
---

# Regex crafting

Write a regular expression that matches exactly what is wanted in the engine that will run it, proven by examples.

## Procedure

1. Establish what the pattern is for: validating a whole string, finding occurrences in text, or extracting parts. State whether it must match the full input or any substring.
2. Identify the engine and its version from the code or tool that will run the pattern (use `grep` to find the call site). Engines differ in lookbehind, named groups, Unicode classes, possessive quantifiers and flag syntax.
3. Collect examples before writing anything: at least five strings that must match and five that must not, including near misses. Ask the user with `ask_user` for real samples and for rulings on borderline cases.
4. Add edge cases to the lists: empty string, leading and trailing whitespace, a trailing newline, mixed case, non-ASCII letters and digits, very long input, and the delimiter character appearing inside a field.
5. Write the pattern from the most specific parts outward. Anchor it when the whole string must match. Use explicit character classes rather than the dot, and bounded quantifiers where the length is known.
6. Write a small test script with `write_file` in the same language and engine as the target. It runs the pattern over both lists and prints each case with pass or fail and the captured groups.
7. Run it with `run_command` and fix the pattern until every case passes. Add each newly found failure to the lists as a permanent case.
8. Check for runaway backtracking. Look for a quantified group that itself contains a quantifier or overlapping alternatives, and time the pattern on a long string that almost matches. Rewrite it when the time grows steeply with length.
9. Make it readable: use the engine's extended or verbose mode with a comment per part where it exists, name the capture groups, and mark groups that capture nothing as non-capturing.
10. Put the pattern in the code with `edit_file`, compiled once rather than per call, and move the example lists into the project's test suite.
11. State in the report what the pattern deliberately does not handle.

## Pitfalls

- Do not use a regular expression to parse nested or recursive formats such as HTML, JSON or source code — use a parser, because patterns cannot track nesting.
- Do not validate email addresses, URLs or dates with a clever pattern alone — use the platform's parser, since the real grammars are larger than any readable pattern.
- Remember that `$` can match before a final newline and that `^` and `$` change meaning in multiline mode — use the engine's absolute end anchor for validation.
- Do not assume `\d`, `\w` and `\s` are ASCII-only — in Unicode mode they match far more characters.
- Escape user-supplied text before inserting it into a pattern — otherwise the user controls the pattern.
- Never run an untested pattern in a bulk find-and-replace over files — review the matches first and confirm the replacement with the user.
