---
name: meeting-notes
description: Turn a transcript or rough notes into decisions, action items with owners, and open questions.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file]
---

# Meeting notes

Turn a raw record of a meeting into notes that say what was decided, who does what by when, and what is still open.

## Procedure

1. Read the whole record with `read_file`, or take it from the user's message. Note the meeting's title, date, attendees and stated purpose as the record gives them.
2. Check whether the project or team has a notes template or an earlier set of notes (use `glob` on the notes directory) and follow its layout. Without one, use the layout in step 7.
3. Mark every decision: a statement the group agreed on or a person with authority settled. Record what was decided and, when given, the reason and who decided.
4. Mark every action item: a task a person accepted or was given. Record the task, the owner by name, and the due date exactly as it was said.
5. Mark every open question: something raised and not settled, with who is expected to answer it when the record says.
6. Resolve gaps honestly. When an owner or a date was not stated, write "owner not stated" or "no date given". When speakers are unlabelled or a passage is unclear, ask with `ask_user` before attributing anything.
7. Write the notes in this order:
   - header with title, date, attendees;
   - a summary of at most three sentences;
   - decisions;
   - action items as a list of owner, task, due date;
   - open questions;
   - topics discussed, one or two lines each, only when they add context.
8. Check each decision and action item against the record with `grep` on a distinctive word, and remove any that the record does not support.
9. Show the notes to the user. Save them with `write_file` only when the user asked for a file, at the path they name or the project's notes location, after confirming with `ask_user` that an existing file may be replaced.
10. Do not send or post the notes to anyone. When the user wants them distributed, give them the final text and let them send it, or confirm recipients and channel with `ask_user` first.

## Pitfalls

- Never assign an owner or a date the record does not state — an invented commitment causes a real dispute later.
- Do not record a suggestion as a decision — "we could" and "we will" are different outcomes.
- Keep each person's words attributed to that person — misattribution in notes that circulate is hard to retract.
- Leave out side remarks, jokes and personal comments — notes are often forwarded beyond the room.
- Do not smooth over a disagreement — an unresolved point belongs under open questions.
- Mark anything confidential in the record and ask before including it — attendees may not want it written down.
