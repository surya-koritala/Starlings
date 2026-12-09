---
name: payment-integration-checklist
description: Check a payment integration for idempotency, webhook handling, secrets, errors and test coverage.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file, edit_file, run_command]
---

# Payment integration checklist

Verify that code which takes payments through a provider is correct, safe to retry and tested, using only the provider's test environment.

## Procedure

1. Read the project's convention files (AGENTS.md, CLAUDE.md, CONTRIBUTING.md) and find the payment code with `grep`. Read the provider's current integration documentation with `web_fetch`.
2. Map the flows: one-off payment, saved method, subscription, refund and dispute, and for each the calls made and the states an order passes through.
3. Check card data never touches the project's servers or logs: card fields are collected by the provider's hosted page or client component, and only tokens reach the backend.
4. Check secrets: keys come from the environment or a secret store, test and live keys are separate, and none appear in the repository, the client bundle or logs. Search with `grep`.
5. Check amounts: money is held in the smallest currency unit as integers with the currency beside it, and the amount is computed on the server, never taken from the client.
6. Check idempotency: every request that creates or captures a charge sends an idempotency key derived from the order, so a retry cannot charge twice.
7. Check webhooks: the signature is verified on the raw body, events are de-duplicated by identifier, out-of-order delivery is handled, the handler answers quickly and does the work after.
8. Check that fulfilment is driven by the confirmed payment state from the webhook or a server-side lookup, not by the browser's return to a success page.
9. Check failures: declines, required extra authentication, timeouts with an unknown outcome, and partial refunds each lead to a defined order state and a clear message to the customer.
10. Run the tests through `run_command` against the provider's test mode with its documented test cards and a replayed webhook. Add missing cases with `write_file` or `edit_file`.
11. Write the checklist result with `write_file`: each item as pass, fail or not applicable with the file reference, and the fixes proposed. Ask the user with `ask_user` before changing live keys, webhook endpoints or anything in the provider's live account.

## Pitfalls

- Never run tests with live keys or real cards — a test that charges is a real charge to a real person.
- Never log full card numbers, security codes or secret keys — logs are widely readable and that breaches card-industry rules.
- Do not trust the client for the amount, the currency or the payment result — all three can be altered by the customer.
- Treat a timeout as unknown, not failed — retrying without an idempotency key can charge twice.
- This checks engineering practice and is not a compliance certification or legal advice — card-industry and regulatory obligations need the provider's guidance and a qualified assessor.
- Do not issue refunds, change prices or alter live configuration without the user's approval — those move real money.
