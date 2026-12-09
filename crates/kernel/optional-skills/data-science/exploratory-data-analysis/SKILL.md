---
name: exploratory-data-analysis
description: Profile a dataset's structure, quality and relationships, and report findings with evidence.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [run_command, write_file]
---

# Exploratory data analysis

Learn what a dataset contains and how far it can be trusted before anyone models or decides with it.

## Procedure

1. Ask what question the data is meant to answer and what one row represents. Use `ask_user` if either is unknown.
2. Inspect the file before loading it: size with `stat_path`, the first lines with `read_file`, and the format, delimiter, encoding and header row.
3. Load it in a script written with `write_file` and run with `run_command`, using the data tools the project already has. Report the row count, column count, and each column's type.
4. Check the grain: find the columns that identify a row and count duplicates on them.
5. Profile each column: missing count, distinct count, minimum, maximum, and quantiles for numbers; the most frequent values for categories; the range for dates.
6. Look for impossible or suspicious values: negative quantities, future dates, placeholder values such as 0, -1 or 9999, and categories that differ only in case or spacing.
7. Examine distributions of the important columns with histograms or count tables, and note skew, spikes and outliers.
8. Examine relationships relevant to the question: grouped summaries, correlations and trends over time. Check whether missing values concentrate in one group or period.
9. Save every figure and table to an output directory, produced by the script so the analysis can be rerun.
10. Write a report: what the data is, quality problems ranked by impact, findings with the number or figure behind each, and open questions for the data's owner.

## Pitfalls

- Never modify the source file — analysis works on a copy or in memory so results stay reproducible.
- Do not report a correlation as a cause — exploratory data cannot separate the two.
- State the denominator with every percentage — a rate without its base cannot be judged.
- Do not drop missing or odd rows silently — they are often the most informative finding.
- Keep personal data out of reports and logs — show aggregates, not individual records.
- Sample large files deliberately and say so — an unstated sample makes counts wrong.
