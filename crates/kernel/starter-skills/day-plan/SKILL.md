---
name: day-plan
description: Plan one day into time blocks from meetings, priorities and energy levels.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file, todo_write]
---

# Plan the day

Lay out a single day as time blocks so the most important work gets the best hours and the rest fits around it.

## Procedure

1. Ask the user with `ask_user` for today's meetings and fixed times, the top one to three things to finish, and the hours they plan to work.
2. Use `memory_query` for their usual focus hours and habits, such as a morning routine or breaks.
3. List free windows between fixed items, leaving ten minutes around meetings.
4. Put the most important task in the longest free window during the user's best focus hours.
5. Batch small tasks (email, messages, admin) into one or two short blocks instead of scattering them.
6. Add breaks and a meal, and leave about one free hour across the day as buffer.
7. Write the plan as a time-ordered list with start time, block name and the concrete first step of each work block.
8. Record the day's tasks with `todo_write`. Save the plan with `write_file` when the user wants a file.
9. Offer an end-of-day check: what was done, what moves to tomorrow.

## Pitfalls

- Do not schedule more work than the free hours — an impossible plan is dropped by mid-morning.
- Do not add or move calendar events without approval — other people see and depend on them.
- Name the first step of each block — a vague block invites procrastination.
- Keep breaks in the plan — skipping them lowers focus later in the day.
