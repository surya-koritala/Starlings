---
name: loan-comparison
description: Compare loan offers on total cost, payments, fees and terms in a side-by-side table.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [run_command, write_file]
---

# Loan comparison

Put several loan offers on one footing so the user can see total cost and risk, not just the headline rate. This is not financial advice.

## Procedure

1. Ask the user with `ask_user` for each offer's documents or figures: amount, nominal rate, fixed or variable, term, payment frequency, fees (arrangement, early repayment, late payment), and any required insurance.
2. Read the offer documents with `read_file` and note where each figure comes from. Mark any missing figure rather than assuming it.
3. Write a script with `write_file` that computes for each offer the regular payment, total paid, total interest, total fees, and the effective annual rate including fees. Run it with `run_command`.
4. For variable rates, add scenarios where the rate rises by one and by three percentage points and show the payment in each.
5. Show the cost of paying off early, using each offer's early repayment terms.
6. Build a side-by-side table and a short list of non-price differences: flexibility, penalties, security required, lender conditions.
7. Write the comparison with `write_file`, stating every assumption.
8. Close with a reminder that choosing a loan belongs to the user and a qualified adviser.

## Pitfalls

- This is arithmetic on the user's figures, not financial advice — borrowing decisions belong to the user and a qualified professional.
- Compare total cost, not the headline rate — fees and terms often change the ranking.
- Do not guess missing terms — a wrong early repayment fee can change the answer.
- Never apply for a loan or share the user's details with a lender — that needs the user's own action and explicit approval.
