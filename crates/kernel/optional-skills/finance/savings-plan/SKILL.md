---
name: savings-plan
description: Turn a savings goal, timeline and budget into a monthly plan with milestones. Not financial advice.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [run_command, write_file, schedule_job]
---

# Savings plan

Work out how much to set aside each month to reach a stated goal by a stated time, and how to track it.

## Procedure

1. Ask the user with `ask_user` for the goal amount, the target date, the amount already saved, the monthly money available after costs, and the interest rate they currently get, if any.
2. Compute the required monthly saving with a script written with `write_file` and run with `run_command`: with no interest, and with the user's stated rate compounded monthly.
3. Compare the required amount with what the user can spare. When it does not fit, show the options: a later date, a smaller goal, or a larger monthly amount, each with its numbers.
4. Suggest milestones (quarterly balances to hit) so progress is visible.
5. Note a buffer for irregular costs, and say that keeping an emergency fund before other goals is a common practice the user may want to discuss with an adviser.
6. Write the plan with `write_file`: monthly amount, milestones, assumptions.
7. When the user wants reminders, create review reminders with `schedule_job` after confirming dates with `ask_user`.

## Pitfalls

- This is a calculation on the user's numbers, not financial advice — where and how to save or invest belongs to the user and a qualified adviser.
- State every assumption, especially the interest rate — results change with it.
- Never move money or set up transfers — that needs the user's own action at their bank.
- Do not promise a return — rates change and investments can lose value.
