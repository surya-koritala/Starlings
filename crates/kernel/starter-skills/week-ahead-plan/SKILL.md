---
name: week-ahead-plan
description: Plan the coming week from commitments, open tasks and goals into a realistic schedule.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file, todo_write]
---

# Plan the week ahead

Turn fixed commitments, open tasks and the user's goals into a week plan that fits the hours they really have.

## Procedure

1. Gather inputs with `ask_user` or `read_file`: the calendar for the week, the open task list, deadlines, and the two or three outcomes that would make the week a success.
2. Use `memory_query` for the user's known working hours, focus times and recurring commitments.
3. Compute free time per day: working hours minus meetings, travel and a buffer of about a fifth for the unexpected.
4. Pick the week's outcomes: at most three, each stated as something finished, not an activity.
5. Break each outcome into tasks with a rough size, and place the biggest blocks into the longest free windows early in the week.
6. Fit deadlines first, then outcome tasks, then small tasks batched into one or two short slots.
7. When the total exceeds the free time, list what moves to next week or gets dropped, and ask the user with `ask_user` to choose.
8. Record the plan's tasks with `todo_write` and write the week plan with `write_file` as a day-by-day list.
9. Suggest one short midweek check to adjust the plan.

## Pitfalls

- Do not fill every hour — plans with no slack fail on the first surprise.
- Do not move meetings or accept invitations on the user's behalf — calendar changes affect other people.
- Name outcomes, not busywork — a week of ticked small tasks can still miss what mattered.
- Respect stated limits on evenings and weekends — overplanning into rest time burns people out.
