---
name: spreadsheet-formulas
description: Write spreadsheet formulas and verify them on known examples, references and edge cases.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file, run_command]
---

# Spreadsheet formulas

Produce a formula that gives the right answer on the user's real sheet layout, verified on cases with known results.

## Procedure

1. Ask the user with `ask_user` which spreadsheet program and locale they use, since function names and argument separators differ.
2. Get the layout: sheet names, the header row, which columns hold what, the data range, and whether rows will be added. Read an exported sample with `read_file` when one is available.
3. Have the user give two or three rows with the result they expect, including one awkward case.
4. Write the logic in plain words before writing the formula: inputs, conditions and output.
5. Choose the simplest functions that express it. Prefer a lookup that matches exactly, and conditional sum or count functions over nested conditionals.
6. Set references deliberately: absolute for fixed cells and ranges, relative for the row being computed, and whole-column or table references when rows will grow.
7. Handle edge cases explicitly: empty cells, text that looks like numbers, zero divisors, missing lookup keys, and duplicate keys.
8. Verify outside the sheet: compute the expected results for the sample rows with a short script written with `write_file` and run with `run_command`, and compare with what the formula should return.
9. Give the formula with the cell it goes in, how to fill it down, and a one-line explanation of each part.
10. Tell the user to test on a copy of the sheet, and state any assumption about formats, such as dates stored as real dates.

## Pitfalls

- Do not wrap everything in a catch-all error function — it hides real faults behind blanks or zeros.
- Never use an approximate-match lookup on unsorted data — it returns a wrong row without any error.
- Do not hard-code numbers such as rates inside formulas — put them in a labelled cell so they can be found and changed.
- Check that numbers and dates are stored as values, not text — text looks right and is skipped by sums.
- Avoid volatile functions in large sheets — they recalculate on every edit and slow the whole file.
- Do not edit the user's original file directly — a formula filled over data cannot always be undone.
