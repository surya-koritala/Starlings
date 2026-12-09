---
name: data-cleaning
description: Clean a dataset with a scripted, logged set of fixes that leaves the raw file untouched.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [run_command, write_file]
---

# Data cleaning

Produce a clean copy of a dataset through a script, so every change is explained, counted and repeatable.

## Procedure

1. Confirm what the cleaned data is for and which columns matter, since that decides which problems are worth fixing.
2. Keep the raw file read-only. Write the cleaning as a script with `write_file` that reads the raw file and writes a new output file.
3. Profile the raw data first through `run_command`: types, missing counts, duplicates and value ranges. Save the numbers as the baseline.
4. Fix structure: header names, column types, date and number formats, encodings, and stray whitespace.
5. Standardize categories: unify case, spelling variants and known synonyms with an explicit mapping table kept in the script.
6. Handle duplicates: define the key that identifies a row, decide which copy to keep, and count how many rows were removed.
7. Handle missing values per column with a stated rule: leave empty, fill with a marked default, derive from other columns, or drop the row. Ask the user with `ask_user` before dropping rows or imputing values in columns that matter.
8. Handle invalid values and outliers: flag them in a new column in preference to removing them, unless a rule proves they are errors.
9. Add assertions at the end of the script: expected types, allowed ranges, unique keys and required columns.
10. Run the script and write a change log: each rule, the rows it affected, and row counts before and after.
11. Compare key totals between raw and cleaned data and explain every difference.

## Pitfalls

- Never overwrite the raw file — every cleaning decision must be reversible.
- Do not clean by hand in an editor or spreadsheet — unrecorded edits cannot be repeated on the next delivery.
- Do not impute silently — filled values look like measurements unless they are marked.
- Do not remove outliers because they are inconvenient — real extremes are data and removal changes results.
- Parse dates and decimal separators with an explicit format — guessed formats swap day and month or shift decimals.
- Keep identifiers as text — numeric parsing strips leading zeros and corrupts long numbers.
