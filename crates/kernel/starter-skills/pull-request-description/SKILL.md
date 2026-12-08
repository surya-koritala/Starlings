---
name: pull-request-description
description: Write a pull request description that says what changed, why, how it was tested, and its risks.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [run_command]
---

# Pull request description

Write a description that lets a reviewer understand the change quickly and know where to look hardest.

## Procedure

1. Look for a pull request template in the repository with `glob` (file names containing "pull_request" in any case), and for guidance in CONTRIBUTING.md, AGENTS.md or CLAUDE.md. If a template exists, fill in every section of it instead of the layout below.
2. Collect the change. Use `git_diff` for uncommitted work. For committed work, use `run_command` only for read-only git queries: the log and the diff between the base branch and the current branch.
3. Read the diff itself, not only the commit messages. Identify the purpose, the main behaviour change and any side changes.
4. Gather the related request or issue text if the user gave one, and the tests that were added or run.
5. Write the description. With no template, use these sections:
   - What: one to three sentences on the change, in reviewer terms;
   - Why: the problem or request it answers, with a link if one was given;
   - How: the approach, and any design choice a reviewer might question;
   - Testing: the exact commands run and their results, and any manual checks;
   - Risks: what could break, compatibility or migration notes, rollout and rollback steps;
   - Follow-ups: work left out on purpose.
6. Write a title in the style of recent pull requests or commit summaries.
7. Point the reviewer to the files or parts that need the most attention.
8. Check each statement against the diff, then deliver the title and description in your reply.

## Pitfalls

- Claim only tests that were actually run — an unrun "tested" line misleads reviewers.
- Do not list every changed file — the diff already shows them; explain intent instead.
- Keep secrets, internal hostnames and personal data out — descriptions are widely visible.
- Do not invent issue links or numbers — leave them out if you do not have them.
- Put breaking changes at the top — they are what reviewers and users most need to know.
- Do not open, update or merge the pull request unless the user asks — that is their decision.
