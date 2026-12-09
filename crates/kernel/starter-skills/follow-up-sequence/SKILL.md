---
name: follow-up-sequence
description: Write a short sequence of follow-up emails with timing, for the user to approve and send.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file, schedule_job]
---

# Follow-up email sequence

Plan two to four polite follow-ups after an unanswered message, each adding something new, and leave every send to the user.

## Procedure

1. Ask the user with `ask_user` for the original message, the recipient and relation, the goal, the deadline if any, and how many follow-ups feel acceptable.
2. Read the original with `read_file` or from the message and state its single request in one line.
3. Plan the timing: a first nudge after a few working days, later ones further apart, and a final close-the-loop message. Adjust to the deadline and the relation.
4. Give each message a new reason to reply: a short summary, a useful fact or resource, an easier option (a yes/no question, a shorter call), and finally a graceful close.
5. Keep each message under about one hundred words, with the request in the first two lines and a reply that takes one sentence.
6. Reply in the same thread for follow-ups unless the user prefers a fresh subject.
7. Write the sequence with `write_file`: for each step the send day, subject, body and the condition to stop (any reply stops it).
8. When the user asks for reminders, create them with `schedule_job` as reminders to review and send, after `ask_user` confirms each date. Never schedule the send itself without approval of the exact text.

## Pitfalls

- Never send or auto-send a follow-up without approval — unwanted repeated mail damages the relation and can breach anti-spam law.
- Do not guilt or pressure ("just bumping this again") — it lowers reply rates and sounds hostile.
- Stop the sequence on any reply, including a no — continuing after a reply is a serious faux pas.
- Do not add recipients to escalate without the user's say — copying a manager changes the relation.
