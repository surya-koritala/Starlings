---
name: speech-draft
description: Write a speech or toast for an occasion, timed for delivery and written for the ear.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file]
---

# Speech draft

Write a speech the user can deliver comfortably within their time slot, in their own voice.

## Procedure

1. Ask with `ask_user` for the occasion, audience, time limit, the speaker's relation to the audience or honoree, the tone, and stories or facts to include.
2. State the one message the audience should remember.
3. Plan the structure: an opening that earns attention (a story, a question, a surprising fact), two or three points each with one example, and a close that returns to the opening.
4. Write for the ear: short sentences, plain words, signposts ("Here is the second thing"), and repetition of the key line.
5. Use the user's own stories with names and details exactly as given; do not invent anecdotes.
6. Time it at about one hundred and thirty words per minute and cut to fit with a margin.
7. Mark pauses and emphasis lightly, and give a version in large-type speaking notes.
8. Save it with `write_file` when asked.

## Pitfalls

- Never invent stories about real people — an untrue anecdote in public embarrasses the speaker and the subject.
- At weddings and memorials avoid in-jokes and topics that could hurt someone present — speeches are remembered.
- Stay under time — overrunning is the most common complaint about speeches.
- Avoid reading lists of names unless asked — they lose the room and risk leaving someone out.
