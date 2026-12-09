---
name: notebook-to-script
description: Convert a notebook into a tested, parameterized script that reproduces the notebook's results.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [run_command, write_file, create_file]
---

# Notebook to script

Turn exploratory notebook code into a script that runs from a clean start, takes its inputs as arguments and gives the same results.

## Procedure

1. Read the notebook with `read_file` and list its cells in execution-count order, noting where that differs from top to bottom.
2. Record reference results: restart and run the notebook top to bottom through `run_command`, and save the key outputs (numbers, table shapes, files). If it fails from a clean start, report that before going further.
3. Read the project's convention files (AGENTS.md, CLAUDE.md, CONTRIBUTING.md) for layout, style and entry-point rules.
4. Sort cells into imports, configuration, data loading, transformation, analysis, output and throwaway exploration. Drop the throwaway cells and list what was dropped.
5. Write the script with `create_file`: imports at the top, each stage as a function with explicit inputs and return values, and a main entry point that calls them in order.
6. Replace hard-coded paths, dates and constants with command-line arguments or a configuration file, with the notebook's values as defaults.
7. Replace display-only calls and notebook magic commands with logging or saved files.
8. Fix every random seed and record library versions in the project's dependency file.
9. Run the script from a clean environment with `run_command` and compare its outputs with the reference results. Explain or fix every difference.
10. Add a small test with `write_file` that runs the pipeline on a tiny sample and checks the output shape and one known value.
11. Keep the notebook unless the user asks to remove it, and report the script path and how to run it.

## Pitfalls

- Never trust the visible cell order — notebooks run out of order and hidden state makes results unrepeatable.
- Do not carry global variables into the script — functions that read globals cannot be tested or reused.
- Strip credentials and tokens found in cells and tell the user — notebooks often hold pasted secrets.
- Do not embed data or large outputs in the script — data belongs in files the script reads.
- Compare numbers with a tolerance, not exact equality — floating-point results vary across library versions.
