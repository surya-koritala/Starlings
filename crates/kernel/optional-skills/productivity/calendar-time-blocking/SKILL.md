---
name: calendar-time-blocking
description: Plan a week as time blocks that fit priorities, meetings, energy and buffers.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file, todo_write]
---

# Calendar time blocking

Turn priorities into a realistic weekly plan of time blocks, so important work has protected time.

## Procedure

1. Ask the user with `ask_user` for the week's priorities, fixed commitments, working hours, and when they focus best.
2. List fixed events first: meetings, appointments and personal commitments.
3. Estimate the time each priority task needs, then add a margin, since tasks usually take longer than estimated.
4. Place deep-work blocks for the top priorities in the user's best focus hours, at least an hour each.
5. Batch shallow work such as messages and admin into one or two short blocks a day.
6. Add buffers between meetings and a flexible block each day for the unexpected.
7. Check the total: if planned time exceeds available time, show the user what does not fit and ask what to drop or move.
8. Write the plan with `write_file` as a day-by-day table, and the tasks with `todo_write`.
9. Suggest a short end-of-week review to compare plan and reality.

## Pitfalls

- Do not fill every hour — a plan without slack breaks on the first surprise.
- Never add, move or decline calendar events for the user without asking — calendars affect other people.
- Protect blocks only where the user can — some roles need open availability.
- Plan rest as well as work — sustained overwork lowers output.
