---
name: project-status-report
description: Write a status report from the project's records with progress, risks, decisions and next steps.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file]
---

# Project status report

Tell stakeholders where a project stands, using evidence from the project's own records, in a form they can read in two minutes.

## Procedure

1. Ask the user with `ask_user` who reads the report, the period it covers, and the format or template previously used. Reuse the earlier report's structure when one exists.
2. Gather evidence for the period: the plan or milestones with `read_file`, the task list with `todo_read`, repository activity with `git_status` and a read-only log query, and notes found with `grep`.
3. Set the overall status as on track, at risk or off track, against the plan's dates and scope. Write one sentence giving the reason.
4. List what was completed in the period as outcomes, each linked to its evidence such as a merged change, a document or a result.
5. Compare milestones with the plan: for each, the planned date, the current forecast and the reason for any change.
6. List risks and blockers. For each give the impact, the owner, the mitigation and the date a decision is needed.
7. List decisions made in the period and decisions needed from the readers, with the options and a deadline.
8. List the next period's planned work, limited to what the team has capacity for.
9. Include the numbers that the project tracks, such as budget used, defects open or test pass rate, with the same definitions as the earlier report.
10. Write the report with `write_file`, status and asks first, detail after. Show it to the user and send nothing; the user distributes it.

## Pitfalls

- Put the status and the asks in the first lines — many readers stop there.
- Report slips when they are first known — late bad news removes the options to respond.
- Do not report activity as progress — "worked on" says nothing about what is finished.
- Never state a status the records do not support — ask the user when evidence is missing.
- Keep definitions stable between reports — a metric that changes meaning hides the trend.
- Leave out confidential details the audience should not see — reports get forwarded.
