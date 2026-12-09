---
name: task-prioritization
description: Prioritise a backlog or to-do list by value, effort, urgency and dependencies into a clear order.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [todo_write, write_file]
---

# Task prioritisation

Turn a long list of tasks into an order the user can act on, with the reasoning visible so it can be changed easily.

## Procedure

1. Collect the tasks from the user and from files they point to with `read_file`, and merge duplicates.
2. Ask the user with `ask_user` for the current goals, hard deadlines, and the time available.
3. Rewrite vague tasks as concrete next actions that start with a verb.
4. For each task, note value toward the goals, rough effort as small, medium or large, deadline, and what it blocks or depends on.
5. Remove or defer tasks that serve no current goal, and list them separately so the user can confirm.
6. Sort: fixed deadlines first, then tasks that unblock others, then high value for low effort, then the rest.
7. Check the top of the list fits the available time; move the rest to a later list.
8. Write the ordered list with `todo_write`, or with `write_file` if the user keeps tasks in a file, with a one-line reason per top task.
9. Ask the user to confirm or reorder, and note any changes as the new baseline.

## Pitfalls

- Do not let urgent but low-value tasks fill the top — ask whether each one truly needs the user.
- Keep the scoring rough — precise scores give false confidence in guesses.
- Respect dependencies — a high-value task blocked by another cannot be first.
- Do not drop a task silently — the user must see what was deferred.
