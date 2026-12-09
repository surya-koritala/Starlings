---
name: bill-check
description: Check a received invoice or bill against the order, contract and earlier bills before payment.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [run_command, write_file]
---

# Check a received bill

Verify an incoming invoice line by line so the user pays only what was agreed, and spot likely fraud before money moves.

## Procedure

1. Ask the user with `ask_user` for the invoice, the matching order, quote or contract, and earlier invoices from the same supplier.
2. Read each document with `read_file`. Record supplier name, invoice number, date, due date, lines, tax and total.
3. Match each line against the order or contract: item, quantity, unit price, period of service. List any line with no match.
4. Recompute line amounts, subtotal, tax and total with a small script written with `write_file` and run with `run_command`, using decimal arithmetic.
5. Compare with earlier invoices: price changes, new fees, and the same invoice number or amount appearing twice.
6. Check the payment details against those on file from earlier invoices; any change of bank account is a warning sign to confirm with the supplier through a known contact, not the invoice's own contact details.
7. Write a short report with `write_file`: matched, mismatched, questions for the supplier, and a pay or hold recommendation for the user to decide.

## Pitfalls

- This is a document check, not financial, tax or legal advice — whether to pay or dispute is the user's decision, with a qualified professional where needed.
- Never pay, schedule a payment or contact the supplier without explicit approval through `ask_user` — payments are hard to reverse.
- Treat changed bank details as possible fraud until confirmed by a known channel — invoice redirection scams are common.
- Use decimal arithmetic for money — floating point errors produce false mismatches.
- Keep invoices and account details out of memory and web searches — they are confidential.
