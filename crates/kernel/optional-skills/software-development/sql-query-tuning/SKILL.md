---
name: sql-query-tuning
description: Speed up a slow SQL query from its measured execution plan, verifying results stay the same.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [run_command, edit_file]
---

# SQL query tuning

Make a slow query faster by reading what the engine really does, changing one thing, and measuring again.

## Procedure

1. Get the exact query with real parameter values, the engine and version, and the measured problem: how slow, how often, since when. Ask the user for what is missing.
2. Find where the query is built in the code with `grep`, including any generated or templated form, so the fix lands in the right place.
3. Work against a database with realistic data volume. Confirm the connection target with the user, and use a replica or a copy when one exists. Run only read statements through `run_command` unless the user approves otherwise.
4. Record the baseline: run the query several times and note the timings and the row count returned. Save the result set, or a checksum of it, for later comparison.
5. Get the execution plan with the engine's explain command, in the form that reports actual rows and timings when running the query is safe. For a statement that writes, use the estimate-only form.
6. Read the plan for the usual causes:
   - a full scan of a large table where a few rows are wanted;
   - estimated rows far from actual rows, which points to stale statistics or a predicate the planner cannot estimate;
   - a function or type conversion on an indexed column that stops the index being used;
   - a sort or hash that spills to disk;
   - a nested loop executed many thousands of times;
   - rows fetched and then discarded by a late filter or a large offset.
7. Look at the existing indexes and table statistics with read-only catalogue queries before proposing a new index.
8. Choose the smallest change that addresses the cause: rewrite the predicate, select fewer columns, replace offset paging with a key range, refresh statistics, or add an index whose column order matches the equality filters first, then the range or sort.
9. Apply one change on the test copy. Creating an index or refreshing statistics on any shared database needs the user's approval through `ask_user`, because builds take locks and space.
10. Measure again the same way, and compare the result set with the baseline. A faster query that returns different rows is a bug.
11. Put the change into the code or a migration with `edit_file`, following the project's conventions, and report the before and after plans and timings and the write cost of any new index.

## Pitfalls

- Do not tune on a small development dataset — the planner chooses different plans at different sizes.
- Do not add an index for every slow query — each one slows writes and takes space.
- Never run an analysing explain on a statement that modifies data without a transaction you roll back — it executes the statement.
- Do not force a plan with hints as a first step — hints go stale when the data changes.
- Measure more than once and note cache state — a second run is often fast only because the pages are warm.
- Check queries issued in a loop by the application — one fast query run a thousand times is the real problem.
