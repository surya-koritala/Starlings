---
name: database-migration
description: Write and rehearse a schema migration that is reversible, lock-aware and safe for running code.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file, edit_file, run_command]
---

# Database migration

Change a database schema in steps that running application code survives, with a rehearsed way back.

## Procedure

1. Find how the project migrates. Read its guides (AGENTS.md, CONTRIBUTING.md) and locate the migration directory and tool with `glob`. Read the two most recent migrations for naming, numbering and style.
2. Write down the target change and, with `grep`, list every query, model and job that touches the affected tables and columns.
3. Learn the table's size and write rate from the user or a read-only query through `run_command`. A change that is instant on a small table can hold a lock for minutes on a large one.
4. Split the change so that old and new application code both work at every step:
   - add new columns as nullable or with a default the engine applies without rewriting the table;
   - backfill in batches in a separate step, never inside the schema-change transaction;
   - add constraints and non-null rules only after the backfill is verified;
   - remove or rename the old column in a later release, after no code reads it.
5. Check each statement's locking behaviour for the engine and version in use against its official documentation with `web_fetch`. Prefer the engine's online or concurrent form for index builds, and set a lock timeout so a blocked migration fails rather than queues behind traffic.
6. Create the migration with the project's generator, or with `write_file` in its format. Write the reverse migration too, and state plainly when a step cannot be reversed because it discards data.
7. Rehearse on a disposable local or test database with `run_command`: apply, run the test suite, roll back, apply again. Rehearse the backfill on a realistic row count when one is available.
8. Update the application code with `edit_file` in the order the split requires, and run the tests against both the old and the new schema where the split allows it.
9. Write the rollout note: order of steps, expected duration, what to watch, and the exact rollback command for each step.
10. Do not run the migration against a shared, staging or production database yourself unless the user approves that exact command and target through `ask_user`, and a fresh backup is confirmed.

## Pitfalls

- Never drop or rename a column in the same release that stops using it — instances still running the old code will fail.
- Do not backfill a large table in one statement — it holds locks and bloats the log for the whole run.
- Do not edit a migration that has already been applied anywhere shared — write a new one, or environments diverge.
- Do not trust a rollback that was never run — an untested down step fails exactly when it is needed.
- Check the connection target before every command — a migration meant for the test database is the classic production accident.
- Do not mix schema change and data change in one transaction on engines that lock for its duration — the lock lasts as long as the slowest part.
