---
name: prioritize-task-list
description: Rank a long task list by impact, urgency and effort, and propose what to drop or delegate.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file, todo_write]
---

# Prioritize a task list

Turn an overloaded list into a short ordered plan with clear reasons, plus explicit lists of what to delegate, defer or drop.

## Procedure

1. Read the list with `read_file` or from the message. Ask with `ask_user` for the user's main goals for the period and any hard deadlines.
2. Clean the list: merge duplicates, split vague items into a concrete next action, and mark items that are waiting on someone else.
3. For each task note impact on the stated goals (high, medium, low), urgency (deadline and cost of delay), and effort (small, medium, large).
4. Sort into four groups: do now (high impact and urgent), schedule (high impact, not urgent), delegate or shrink (urgent, low impact), drop or defer (neither).
5. Within do now, order by deadline, then by tasks that unblock others, then smallest first.
6. Check the do-now group fits the available time; move the overflow to schedule and say so.
7. Present the ordered list with a one-line reason per task, and the delegate and drop lists for the user to confirm with `ask_user`.
8. Record the confirmed order with `todo_write`, and save a copy with `write_file` when asked.

## Pitfalls

- Ask about goals before ranking — impact is undefined without them.
- Do not delegate or decline on the user's behalf — those are messages to other people that need approval.
- Avoid ranking every task "high" — a priority list with no lows is not a priority list.
- Keep waiting-on items visible — they need a follow-up even though they are not the user's work.
