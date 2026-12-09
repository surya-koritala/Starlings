---
name: payment-reconciliation
description: Reconcile payment processor records with orders and bank deposits, and explain every difference.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [create_file, run_command, write_file]
---

# Payment reconciliation

Match what customers paid, what the payment processor settled, and what reached the bank, and explain every difference. Accounting and tax treatment belong to the user and a qualified professional.

## Procedure

1. Ask the user with `ask_user` for the period, the exports to use (orders, processor transactions, payouts, bank statement), and the currency rules.
2. Read each export with `read_file`, and note its time zone, currency, and whether amounts are gross or net.
3. Normalise with a script made with `create_file`: one currency unit, one time zone, consistent identifiers and signs.
4. Match orders to processor charges by order or payment identifier, then charges to payouts by the processor's payout identifier, then payouts to bank deposits by amount and date window.
5. Account for fees, refunds, chargebacks, reserves, currency conversion and adjustments as separate lines.
6. Run the script with `run_command` and produce lists of unmatched items on each side and the totals at each stage.
7. Investigate each unmatched item and record its cause: timing, partial refund, duplicate, failed payout, or a missing record.
8. Write the report with `write_file`: totals per stage, the bridge between them, open items with owners, and recurring causes.

## Pitfalls

- Never issue refunds, reverse charges or move money — those actions need the user's explicit approval through `ask_user`.
- Watch time zones at period edges — they create false mismatches.
- Match on identifiers before amounts — equal amounts collide often.
- Keep card numbers and personal data out of outputs — only identifiers are needed.
- Tax and accounting conclusions belong to a qualified professional.
