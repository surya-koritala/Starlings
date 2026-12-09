---
name: agent-checkpoint-resume
description: Make a long-running agent task resumable with checkpoints, progress files and idempotent steps.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file, todo_write, create_file]
---

# Agent checkpoint and resume

Structure a long agent task so that it can stop at any point, from a crash, a limit or a handoff, and continue without repeating or losing work.

## Procedure

1. Split the task into steps with clear inputs and outputs, and record them with `todo_write`.
2. Create a progress file with `create_file` holding the goal, the plan, the status of each step, key decisions with reasons, and the location of outputs.
3. After each step, write its result and update the progress file with `write_file` before starting the next.
4. Make each step idempotent: check whether its output already exists and is valid before redoing it.
5. For steps that change external systems, record a request key and check the system's state on resume rather than repeating the action.
6. Save intermediate artifacts in files, not only in the agent's context, since context is lost on restart.
7. On resume, read the progress file with `read_file`, verify the last completed step's output, then continue from the first incomplete step.
8. Keep a short log of failures and what was changed, so a restart does not repeat a failing approach.
9. When finished, mark the task complete in the progress file with a summary of outputs.

## Pitfalls

- Do not keep state only in conversation — it disappears at the next start.
- Verify on resume rather than trusting the file — a crash may have left a half-written output.
- Never repeat an external payment, message or deletion on resume without checking — duplicates are hard to undo.
- Keep the progress file short and current — a long stale log misleads the next run.
