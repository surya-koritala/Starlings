---
name: analyze-tabular-data
description: Load a CSV or spreadsheet export, profile it, and answer a question with a small checked script.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file, run_command]
---

# Analyse tabular data

Answer a question from a table of data with a script that can be rerun, after checking that the data means what it appears to mean.

## Procedure

1. Write down the question as a measurable statement: which quantity, over which rows, grouped by what, for which period. Ask with `ask_user` when a term such as "active" or "revenue" has more than one definition.
2. Inspect the file before loading it. Use `stat_path` for its size and `read_file` on the first lines to learn the delimiter, the header row, the quoting, the encoding and the decimal and date formats.
3. See which tools exist with `run_command` (a Python interpreter with or without a data-frame library, a SQL shell, or standard text tools) and use what is installed. Ask before installing anything.
4. Write a short script with `write_file` in a scratch or analysis directory, never over the source data. It loads the file with explicit delimiter, encoding and column types.
5. Profile the data in that script and run it with `run_command`:
   - row and column counts;
   - each column's type, missing count and number of distinct values;
   - minimum, maximum and a few sample values;
   - duplicate rows and duplicate keys.
6. Resolve what the profile shows before computing: mixed units, text in numeric columns, placeholder values such as 0 or 9999 used for "unknown", dates in two formats, totals rows mixed in with detail rows. State each cleaning rule in the script.
7. Compute the answer in the script, with the filters and grouping written out so a reader can see exactly which rows count.
8. Check the result at least two ways: rows kept plus rows dropped equals the total; group sums equal the overall sum; one or two groups recomputed by a different method or by hand from the raw rows.
9. Report the answer with its unit and period, the number of rows it rests on, each cleaning rule and how many rows it affected, and the path of the script.
10. State what the data cannot support, such as a cause, a trend from too few points, or a population the file does not cover.

## Pitfalls

- Never edit or overwrite the source file — the analysis must be repeatable from the original.
- Do not trust a column name — check its values, because "date" may hold text and "amount" may mix currencies.
- Do not drop rows with missing values silently — say how many and why, since they may be the interesting ones.
- Do not report an average without the count and spread behind it — a mean of three rows looks like a mean of three thousand.
- Watch joins for row multiplication — a duplicate key on either side inflates every total.
- Do not print whole tables of personal data into the transcript — show aggregates and a few masked samples.
- Do not present a correlation as a cause — a table shows what happened together, not why.
