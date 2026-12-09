---
name: weekly-review
description: Review the past week's work and commitments, then set a short prioritized plan for the next one.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file, todo_write]
---

# Weekly review

Close out one week and plan the next from the user's own records, so nothing committed is forgotten and the plan fits the time available.

## Procedure

1. Ask the user with `ask_user` where their records live (task lists, notes, calendar export, project directories) and which week is being reviewed.
2. Gather what happened: read the task list with `todo_read`, notes and journals with `read_file`, and stored context with `memory_query` and `session_search`.
3. List what was completed, grouped by project or area of life.
4. List what was planned but not done, and for each one mark it as carry over, reschedule, delegate or drop. Ask the user to decide the ones that are not obvious.
5. Collect loose ends: promises made to others, things the user is waiting on from others, and notes that contain an action. Turn each into a task with a next step.
6. Look ahead: list fixed commitments and deadlines for the next two weeks from the calendar or notes the user provided.
7. Have the user pick at most three outcomes that would make next week a success, and check they fit the time left after fixed commitments.
8. Update the task list with `todo_write`: remove finished items, add the new tasks and mark the chosen priorities.
9. Write the review with `write_file` in the user's notes location: done, not done and why, lessons, next week's three outcomes, and the waiting-for list.
10. Show the user the summary and the changed task list for confirmation.

## Pitfalls

- Work from records, not recollection — memory keeps the recent and the loud and loses the rest.
- Do not drop or reschedule a commitment to another person without the user's decision — it is their promise.
- Keep next week's priorities to three — a longer list is a wish list and nothing on it is a priority.
- Record why unfinished work was unfinished — the same cause repeats until it is named.
- Do not contact anyone or edit a calendar on the user's behalf unless asked — the review organizes and the user acts.
