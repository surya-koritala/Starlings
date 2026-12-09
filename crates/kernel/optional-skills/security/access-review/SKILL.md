---
name: access-review
description: Review who has access to systems and data, find excess or stale access, and plan removals.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [run_command, write_file]
---

# Access review

Check that every account and permission on a set of systems is still needed, and produce a list of changes for the owners to approve.

## Procedure

1. Ask the user with `ask_user` which systems are in scope, who owns each, and the source of truth for current staff and roles.
2. Export accounts and permissions for each system with read-only commands through `run_command` or from admin exports, including service accounts, API keys and shared accounts.
3. Join exports with the staff list: flag accounts of people who left, changed role, or are unknown.
4. Flag excess access: admin rights beyond need, direct grants instead of group roles, and permissions unused for a long period where usage data exists.
5. Flag risky configurations: accounts without multi-factor authentication, keys never rotated, shared credentials, and external collaborators.
6. For service accounts and keys, find an owner and the systems that use them before proposing removal.
7. Write a review sheet with `write_file`: account, system, access, finding, proposed action and owner.
8. Ask each owner to approve or reject each action through the user. Never remove or change access without that approval.
9. After approved changes, re-export and confirm the result.

## Pitfalls

- Removing a service key can break production — confirm what uses it first.
- Do not rely on last-login alone — some accounts are used only rarely but legitimately.
- Keep the export files private and delete them when done — they map the organisation's access.
- Review on a schedule — access grows back.
