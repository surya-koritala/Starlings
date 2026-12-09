---
name: budget-from-statements
description: Build a categorized spending summary and budget draft from exported account statements.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [run_command, write_file]
---

# Budget from statements

Turn exported account statements into a categorized record of income and spending and a draft budget the user can adjust.

## Procedure

1. Ask the user with `ask_user` for the statement exports (CSV or similar), the accounts and period they cover, the currency, and any categories they already use.
2. Inspect each file with `read_file`: columns, date format, decimal separator, and whether spending is negative or in a separate column.
3. Write a script with `write_file` that loads all files into one table with date, account, description, amount and a sign convention that is the same for every account. Run it with `run_command`.
4. Reconcile each account: opening balance plus the transactions equals the closing balance on the statement. Report any gap before going on.
5. Remove transfers between the user's own accounts and card payments that would count spending twice, and list what was removed.
6. Categorize with an explicit rule table in the script that maps description patterns to categories. Put unmatched rows in "uncategorized" and ask the user about the large ones.
7. Summarize per month and category: totals, the share of income, and the month-to-month range.
8. Separate fixed costs, variable costs, irregular annual costs spread per month, and income. List recurring charges with their amount and frequency.
9. Draft the budget: for each category, the past monthly average beside an empty target column, and the resulting surplus or shortfall. The user sets the targets.
10. Write the summary and the budget with `write_file` in a local location the user chooses, and report the uncategorized total.

## Pitfalls

- This organizes the user's own figures and is not financial, tax or investment advice — decisions about saving, debt and investing belong to the user and a qualified adviser.
- Keep statements and outputs on the user's machine — never send transactions, account numbers or balances to a web service or search query.
- Do not store account numbers or balances in memory — financial data must not persist beyond the files the user controls.
- Never guess a category for a large or unclear transaction — a wrong label distorts the totals the budget rests on.
- Do not log in to, move money in or change anything at a bank or payment account — this skill works only on exported files.
- Check the reconciliation before trusting any total — a missing page or duplicate export makes every later number wrong.
