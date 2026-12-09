---
name: agent-guardrails
description: "Add guardrails to an AI agent: permissions, approvals, limits, input checks and audit logging."
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [create_file, run_command]
---

# Agent guardrails

Limit what an AI agent can do, so that mistakes or manipulated inputs cannot cause serious harm, while it still completes its tasks.

## Procedure

1. List every action the agent can take and rate each by impact: read, reversible change, irreversible change, money or external communication.
2. Ask the user with `ask_user` which actions need human approval, which are forbidden, and what budgets apply.
3. Apply least privilege: scoped credentials, allow-lists of paths, hosts and commands, and read-only access by default.
4. Require approval for irreversible, financial and outward-facing actions, showing the exact action and its effect.
5. Set limits on steps, spending, time and rate, with a clean stop and report when one is reached.
6. Mark untrusted content (web pages, emails, files, tool outputs) as data in the agent's context, and never let it change the agent's permissions.
7. Validate tool arguments before execution: paths inside allowed roots, amounts within limits, recipients on allow-lists.
8. Run risky actions in a sandbox or a dry-run mode where available.
9. Log every action with its arguments, result and approval to an audit trail.
10. Write tests with `create_file` that attempt forbidden actions and injected instructions, and run them with `run_command`.

## Pitfalls

- Do not rely on the system prompt as the only control — prompts can be overridden by injected text.
- Make approvals specific — "approve all" turns a control into a click.
- Fail closed — on an error in a check, block the action.
- Review the audit log regularly — a log nobody reads protects no one.
- Never weaken a guardrail without the user's explicit decision.
