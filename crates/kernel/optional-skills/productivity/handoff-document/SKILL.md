---
name: handoff-document
description: Write a handoff document so another person can take over a piece of work without losing context.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file]
---

# Handoff document

Pass a piece of work to another person with everything they need to continue: state, open threads, contacts, access and risks.

## Procedure

1. Ask the user with `ask_user` who is receiving the work, from when, and whether the handoff is temporary or permanent.
2. Gather the current state from files, task lists and notes with `read_file` and `glob`.
3. Write a one-paragraph summary: the goal of the work, where it stands, and the next milestone.
4. List open items with status, next action, owner, due date and links.
5. List decisions already made with their reasons, and decisions still pending with the options.
6. List people involved and what each one is waiting on or can help with.
7. List systems and access the receiver needs, and how to request each; refer to credentials by where they are stored, never by value.
8. List known risks, recurring tasks and their schedules, and things that look wrong but are intentional.
9. Write the document with `write_file`, and suggest a short call to walk through it and answer questions.

## Pitfalls

- Never copy passwords or keys into the document — handoffs get forwarded.
- Lead with what needs action soon — readers stop before the end.
- Note unwritten agreements — promises made in conversation disappear in a handoff.
- Do not assume shared vocabulary — define internal names and abbreviations.
