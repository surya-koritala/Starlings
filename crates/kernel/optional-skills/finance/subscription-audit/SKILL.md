---
name: subscription-audit
description: Find recurring subscriptions in statements and list costs, renewal dates and cancel candidates.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [run_command, write_file]
---

# Subscription audit

Find every recurring charge in the user's statements, show what it costs per year, and let the user decide what to keep.

## Procedure

1. Ask the user with `ask_user` for statement exports covering at least three months, ideally twelve, plus any list of subscriptions they already know.
2. Inspect the files with `read_file`, then write a script with `write_file` that loads them, normalizes merchant names, and finds charges repeating at regular intervals with similar amounts. Run it with `run_command`.
3. List each recurring charge: merchant, amount, frequency, yearly cost, first and last seen, and any price change over the period.
4. Flag duplicates (two plans for one service), free trials that turned into paid plans, and charges the user does not recognize.
5. Ask the user with `ask_user` to mark each one keep, downgrade, cancel, or unknown.
6. For cancel candidates, find the provider's official cancellation steps with `web_search` and note the renewal date and any notice period.
7. Write the audit with `write_file`: the table, the yearly total, and the potential yearly saving from the user's choices.

## Pitfalls

- Do not cancel, downgrade or sign in to any account on the user's behalf — those actions need the user, with explicit approval through `ask_user` for any step taken.
- This organizes spending data and is not financial advice — what to keep is the user's decision.
- Treat unrecognized charges as possible fraud and tell the user to contact their bank — unauthorized charges have time limits for disputes.
- Keep statements local and out of memory — transaction data is private.
