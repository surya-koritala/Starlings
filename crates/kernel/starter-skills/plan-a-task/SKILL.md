---
name: plan-a-task
description: Break a goal into ordered, checkable steps, confirm the scope, and track progress to the end.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [todo_write]
---

# Plan a task

Turn a goal into a short list of steps that can each be checked, agree the scope before working, and keep the list true as work proceeds.

## Procedure

1. Restate the goal in one sentence, together with the result that will show it is done (a passing command, a file that exists, an answer delivered).
2. Gather the facts the plan depends on before writing it. Read the project's guides (AGENTS.md, CLAUDE.md, CONTRIBUTING.md) with `read_file`, find the affected files with `glob` and `grep`, and check `todo_read` for a list that already exists.
3. List what is in scope and what is out of scope. When the goal can be read two ways, or the work would touch something the user did not name, ask with `ask_user` before planning further.
4. Split the work into steps. Each step:
   - starts with a verb and names the thing it changes or produces;
   - has one check that proves it is finished;
   - is small enough to finish and verify in one sitting.
5. Order the steps so each one has what it needs from the steps before it. Put the riskiest or least understood step early, so a wrong assumption surfaces before much work rests on it.
6. Mark the steps that delete, overwrite, send, publish, pay or change a shared system. Those need the user's approval through `ask_user` when they are reached.
7. Record the plan with `todo_write`, every step pending. Show the user the plan and wait for their agreement when the work is large, costly or hard to undo.
8. Work one step at a time. Mark a step in progress with `todo_write` when it starts, and completed only after its check has passed.
9. When a fact changes the plan, update the list with `todo_write` first: add, split, reorder or remove steps, and tell the user what changed and why.
10. At the end, read the list with `todo_read`, confirm every step is completed or explicitly dropped, run the check from step 1, and report the result with anything left open.

## Pitfalls

- Do not plan from memory of how projects usually look — read this project's files first, or the steps will not match it.
- Keep one step in progress at a time — several half-done steps hide which one broke something.
- Never mark a step completed because the code was written — only its check passing proves it.
- Do not grow the scope silently — extra work the user did not ask for costs them review time and risk.
- Avoid steps such as "improve" or "handle" with no object or check — nobody can tell when they are done.
- Do not keep following a plan a new fact has made wrong — update the list, then continue.
