---
name: write-a-skill
description: Turn a procedure that worked into a reusable skill with steps, pitfalls and reasons.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [skill_propose]
---

# Write a skill

Capture a procedure that has been proven on a real task as a skill another agent can follow without the original context.

## Procedure

1. Check the procedure is worth a skill: it was carried out to a verified result, it has several steps, and it is likely to be needed again.
2. Name the class of task, not the instance. "Rotate an expired credential" is a class; one service's rotation on one machine is an instance.
3. Look for an existing skill that covers the class with `glob` and `grep` over the skill directories. Prefer proposing an improvement to that skill over a near-duplicate.
4. Write a one-line description that says what the skill does, in words a person would use when asking for that task.
5. Write the procedure as numbered steps. Each step is one action with a checkable result, and names the tool it uses. Keep the order in which the steps must happen.
6. Replace every specific with its general form: project names, paths, hostnames, ticket numbers and dates become "the project's convention file", "the target directory" and so on.
7. Write pitfalls as a rule followed by its reason. Include the mistakes that actually cost time and the checks that caught them.
8. Add a confirmation step before anything that deletes, overwrites, sends, publishes, pays or changes a shared system.
9. List only the state-changing tools the procedure uses.
10. Re-read the draft as a stranger would. Remove anything that only makes sense with the original task in mind, then submit it with `skill_propose`.

## Pitfalls

- Write rules, not a story of what happened — the reader needs what to do, not how it was discovered.
- Do not invent conventions for code — point to the project's own files such as AGENTS.md, CLAUDE.md and CONTRIBUTING.md.
- Never include secrets, personal data or machine-specific paths — skills are shared and reused elsewhere.
- Keep it short enough to read in a minute — a long skill is skimmed and its important step is missed.
- Do not propose a skill from a procedure that has not been verified to work — an untested skill spreads its error to every later use.
