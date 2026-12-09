---
name: meeting-agenda
description: Prepare a meeting agenda with a goal, timed items, owners, pre-reads and expected decisions.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file]
---

# Meeting agenda

Prepare an agenda that makes a meeting short and useful: a clear goal, items that each end in an outcome, and the reading done beforehand.

## Procedure

1. Ask the user with `ask_user` for the meeting's purpose, length, attendees, and what must be true when it ends.
2. Check whether the meeting is needed: if the goal is only to share information, suggest a written update instead and let the user decide.
3. Collect candidate items from the user, open action items from previous notes read with `read_file`, and pending decisions.
4. For each item, write the outcome type (decide, discuss, inform), the owner who leads it, and the time allowed.
5. Order items with decisions first, while attention is high, and information items last or in a pre-read.
6. Attach pre-reads with links and say what each attendee should think about before arriving.
7. Leave a few minutes at the end to confirm decisions, owners and due dates.
8. Check the total time fits the slot with a small buffer; cut or move items that do not fit.
9. Write the agenda with `write_file` in a format ready to paste into an invitation.

## Pitfalls

- Do not list topics without outcomes — "budget" invites talk, "approve the budget" invites a decision.
- Keep the attendee list to those needed for the decisions — each extra person adds time.
- Send pre-reads early enough to be read — late pre-reads become live reading.
- Do not send the invitation for the user without approval — ask with `ask_user` first.
