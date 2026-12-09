---
name: chart-from-data
description: Produce an honest, readable chart from a data file with a script that can be rerun.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [run_command, write_file]
---

# Chart from data

Turn a data file into a chart that makes one point clearly and can be regenerated when the data changes.

## Procedure

1. State the single point the chart must make and who will read it. Ask the user with `ask_user` when it is not clear.
2. Inspect the data with `read_file`: columns, types, units, row count and the time or category range.
3. Choose the form from the point: a line for change over time, bars for comparing categories, a scatter for a relationship, a histogram for a distribution. Avoid pie charts beyond a few slices.
4. Write a plotting script with `write_file` using the charting library the project already uses. Load the data from the file; do not paste values into the script.
5. Prepare the data in the script: filter, aggregate and sort so the order carries meaning (by value or by time).
6. Label everything: a title that states the finding, axis labels with units, and a legend or direct labels. Note the data source and date range in a caption.
7. Set honest scales: start bar axes at zero, mark a logarithmic axis clearly, and keep the same scale across panels that are compared.
8. Use a palette that stays distinguishable for colour-blind readers and in greyscale, and do not rely on colour alone.
9. Run the script with `run_command`, save the image to a file, and open or inspect the output to confirm it rendered and no labels overlap or are cut off.
10. Report the output path, the script path, and any rows excluded and why.

## Pitfalls

- One chart, one point — a chart that tries to show everything shows nothing.
- Never truncate a bar axis to exaggerate a difference — bar length is read as magnitude.
- Do not use two different y-axes on one chart without need — the crossing point is arbitrary and misleads.
- Do not smooth or aggregate without saying so — the reader assumes they see the data.
- Show the number of observations when groups are small — a tall bar from three rows looks as solid as one from three thousand.
