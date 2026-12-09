---
name: goal-to-delegated-subtasks
description: Break a large goal into independent subtasks, delegate them to agents and merge checked results.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [todo_write, delegate_task, spawn_agent, write_file]
---

# Break a goal into delegated subtasks

Split a goal too big for one pass into well-briefed subtasks for other agents, then check and combine what comes back.

## Procedure

1. Restate the goal and the definition of done in two or three sentences. Confirm with `ask_user` when success is unclear.
2. Break the goal into subtasks that each have one output, can be checked on their own, and need little shared state. Note dependencies between them.
3. Keep in your own hands anything small, anything that needs the whole picture, and any step that changes shared files or external systems.
4. Record the plan with `todo_write`: subtask, owner (self or agent), dependency, and status.
5. Write a brief for each delegated subtask: the goal, the inputs and where they live, what is already known or ruled out, the exact output format, the scope limits, and what the agent must not change.
6. Launch independent subtasks together with `delegate_task` or `spawn_agent`; start dependent ones only after their inputs arrive.
7. Check every result before using it: does it match the requested format, is it backed by evidence, does it conflict with another result. Re-run or narrow a subtask that failed rather than patching over it.
8. Merge the results yourself, resolve conflicts explicitly, and update `todo_write` as items close.
9. Report the combined outcome, what was verified, and anything left open. Save it with `write_file` when asked.

## Pitfalls

- Do not delegate a task you cannot describe clearly — a vague brief returns confident but wrong work.
- Do not let several agents edit the same files at once — their changes overwrite each other.
- Never pass on approval-requiring actions (sending, buying, posting, deleting) to a subagent — those need the user's explicit approval via `ask_user`.
- Treat subagent output as a claim to check, not a fact — errors arrive in the same confident tone as findings.
- Keep the number of parallel agents small — each one costs tokens and review time.
