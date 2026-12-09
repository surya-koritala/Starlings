---
name: tax-document-checklist
description: Build a checklist of documents to gather before a tax return, from the user's situation.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file, todo_write]
---

# Tax document checklist

Help the user gather everything a tax return or an accountant will need, so nothing is missing at the deadline.

## Procedure

1. Ask the user with `ask_user` for the country or tax jurisdiction, the tax year, and their situation: employment, self-employment, property, investments, pensions, dependants, moves, and large one-off events.
2. Check the tax authority's own guidance with `web_search` and `web_fetch` for that jurisdiction and year, and note links to the official pages used.
3. Build the checklist by income source: payslips and year-end statements, invoices and business records, rental income and costs, investment and interest statements, pension statements.
4. Add deductions and credits the user may have documents for: charitable gifts, childcare, education, work expenses, as the official guidance lists them.
5. Add identity and admin items: tax reference numbers, last year's return, bank details for any refund.
6. Mark each item as have, need to request (and from whom), or not applicable.
7. Note the filing and payment deadlines from the official source.
8. Write the checklist with `write_file` and record the open items with `todo_write`.

## Pitfalls

- This is a checklist, not tax advice — what to claim and how to file belongs to the user and a qualified tax professional.
- Use only official sources for rules and deadlines — tax rules change yearly and vary by place.
- Do not store tax reference numbers, income figures or identity documents in memory — they are sensitive personal data.
- Never file, submit or pay anything on the user's behalf — filing is a legal act in the user's name.
