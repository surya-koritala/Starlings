---
name: invoice-from-timesheet
description: Prepare a draft invoice from a timesheet with checked totals, for the user to review and send.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [run_command, write_file]
---

# Invoice from timesheet

Turn recorded hours into a draft invoice whose every line can be traced to the timesheet, and leave sending to the user.

## Procedure

1. Ask the user with `ask_user` for the timesheet, the client and project, the billing period, the rate or rates, the currency, the tax treatment, the payment terms, and their earlier invoice to reuse as a template.
2. Read the timesheet with `read_file` and check it: dates inside the period, no overlapping or duplicate entries, no entry without a description, and hours in one unit.
3. Separate billable from non-billable entries by the user's rule and list the non-billable ones for confirmation.
4. Group billable entries into invoice lines as the earlier invoice did, by task, by week or by person, with hours, rate and amount for each.
5. Apply the agreed rounding rule once, to the line or to the total as the contract says, and state it.
6. Compute the subtotal, any tax at the rate the user gave, and the total with a script written with `write_file` and run with `run_command`. Use decimal arithmetic, not binary floating point.
7. Take the invoice number from the user's own sequence, the issue date from the user or the system clock, and the due date from the payment terms.
8. Fill the template with the sender and client details the user supplied, the lines, totals, terms and payment instructions exactly as given by the user.
9. Cross-check: total hours on the invoice equal the billable hours in the timesheet, and the lines sum to the subtotal.
10. Write the draft with `write_file`, marked as a draft, with a short reconciliation note. The user reviews it, and sending it or recording it in an accounting system happens only after they approve through `ask_user`.

## Pitfalls

- Never send an invoice or post it to an accounting system without approval — an invoice is a legal demand for payment in the user's name.
- Never invent or reuse an invoice number, a tax rate or bank details — these come only from the user and errors have legal and financial effect.
- This prepares a document and is not tax or accounting advice — which tax applies and how to report it is for the user and their accountant.
- Use decimal arithmetic for money — binary floating point produces totals that are off by a cent.
- Do not bill hours the timesheet does not show — every line must trace to entries.
- Keep client and rate details out of memory and shared files — they are confidential business data.
