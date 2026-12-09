---
name: expense-report
description: Compile receipts into an expense report that follows a stated reimbursement policy.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [run_command, write_file]
---

# Expense report

Turn a set of receipts into a clean expense report that matches the employer's or client's policy, for the user to submit.

## Procedure

1. Ask the user with `ask_user` for the receipts (files or a folder), the period or trip, the policy or template, the currency for reimbursement, and the cost centre or project code.
2. Read each receipt with `read_file`. Record date, merchant, category, amount, currency, tax shown, and payment method.
3. Flag receipts that are unreadable, missing or lack a date or amount, and ask the user about them.
4. Convert foreign currency using the rate the policy specifies (often the card statement or a stated daily rate), and record the rate and source.
5. Check each item against the policy: category limits, per-day allowances, non-reimbursable items, and required approvals. List exceptions with the rule each one breaks.
6. Compute totals per category and overall with a script written with `write_file` and run with `run_command`, using decimal arithmetic.
7. Fill the template or write the report with `write_file`: one line per receipt, a receipt reference, totals and the exceptions list.
8. Leave submission to the user; submit through any tool only after explicit approval with `ask_user`.

## Pitfalls

- Never claim an expense twice or without a receipt the policy requires — duplicate claims can be treated as misconduct.
- This is bookkeeping help, not tax advice — what is deductible or taxable belongs to the user and a qualified adviser.
- Record the currency rate and its source — reviewers query unexplained conversions.
- Keep card numbers out of the report — show only the last digits when the policy asks for them.
