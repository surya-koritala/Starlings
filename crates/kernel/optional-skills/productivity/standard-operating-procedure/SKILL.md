---
name: standard-operating-procedure
description: Write a standard operating procedure for a repeated process, tested by someone who follows it.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file, create_file]
---

# Standard operating procedure

Write down a repeated process so that a capable person who has never done it can do it correctly the first time.

## Procedure

1. Ask the user with `ask_user` for the process, its trigger, its end result, who performs it, and how often.
2. Collect existing notes, checklists and messages about the process with `read_file`, and ask the person who does it now to describe a recent run.
3. Define scope: where the process starts and ends, and what it does not cover.
4. List prerequisites: access, tools, materials and information needed before starting.
5. Write numbered steps, one action each, in the imperative, with the expected result of each step and screenshots or examples where a step is easy to get wrong.
6. Add decision points as "if this, then that", and the steps for common exceptions.
7. Mark safety, legal or money-related steps clearly, with who must approve them.
8. Add a short checklist version at the end for experienced users.
9. Record owner, version and review interval at the top, and save with `create_file` or `write_file`.
10. Have someone new follow it while the user watches, and fix every place they hesitate.

## Pitfalls

- Do not write from memory alone — real runs reveal skipped steps.
- Keep one action per step — combined steps get half done.
- Never include passwords or secrets — point to where they are stored instead.
- Safety-critical or regulated procedures need sign-off from a qualified professional — the user decides who.
- Review it on a schedule — a stale procedure is worse than none.
