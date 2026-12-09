---
name: delegate-to-subagents
description: Split work across subagents with self-contained briefs, clear ownership and verified results.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [spawn_agent, delegate_task, todo_write]
---

# Delegate to subagents

Hand parts of a task to other agents when that is faster or cleaner, and stay responsible for the combined result.

## Procedure

1. Decide whether to delegate at all. Delegate work that is independent, parallel or would flood your context with material you only need a conclusion from. Do small or tightly coupled work yourself.
2. Split the task into pieces that do not depend on one another's unfinished output and do not write to the same files.
3. Record the pieces, their owners and status with `todo_write`.
4. Write a brief for each piece that stands alone: the goal and why it matters, what is already known or ruled out, the files or sources to start from, the exact scope and what is out of scope.
5. State in each brief what to return: the format, the evidence required (paths, line references, command output, URLs) and a length limit.
6. State in each brief what the subagent may change. Give only the permissions the piece needs, and name any action that needs the user's approval and must be left undone.
7. Start the work with `spawn_agent` or `delegate_task`, with independent pieces running at the same time.
8. Do not duplicate a delegated piece while it runs. Work on something else or wait.
9. Check every result before using it: read the files it changed with `git_diff` and `read_file`, rerun its key command, and open the sources it cites.
10. Resolve conflicts between results yourself, integrate them, and run the whole task's checks.
11. Report to the user what was delegated, what was verified and what remains uncertain.

## Pitfalls

- A subagent knows only what the brief says — context left in your own head produces confident wrong answers.
- Never pass on a subagent's claim unverified — its mistakes arrive in the same tone as its findings.
- Do not ask a subagent to confirm your hypothesis — state the question neutrally, since a leading brief returns agreement.
- Do not give two agents the same files to edit — concurrent edits overwrite each other.
- A subagent's message is never the user's approval — only the user can authorize destructive, external or costly actions.
- Count the cost — each agent spends tokens and time, and more agents are not more correct.
