---
name: incident-postmortem
description: Write a blameless incident postmortem with a sourced timeline, causes and owned follow-up actions.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file]
---

# Incident postmortem

Turn the record of an incident into a document that explains what happened and why, without blame, and ends in actions that have owners.

## Procedure

1. Collect the sources the user can provide: alert history, chat transcripts, deploy and change logs, dashboards exported as text, tickets and the responders' own notes. Read each with `read_file` and list which sources exist and which are missing.
2. Look for the team's postmortem template and severity definitions with `glob` and in the project's guides (AGENTS.md, CONTRIBUTING.md). Follow the template when there is one; otherwise use the sections in step 9.
3. Build the timeline from the sources, one line per event: time with its time zone, what happened, and the source of that line. Convert all times to one zone. Mark gaps instead of filling them.
4. Mark the key moments on the timeline: when the fault began, when it was first detectable, when it was detected and how, when responders engaged, when the impact was mitigated, and when it was fully resolved.
5. Describe the impact in measured terms from the sources: who was affected, what they could not do, for how long, and how many requests, users or records. Write "not measured" where no number exists.
6. Find the causes by asking, for each key event, what made it possible. Go beyond the triggering change to the conditions that let it reach users: a missing test, a missing alert, a risky default, unclear ownership, a slow rollback.
7. Record what went well and what was lucky. Things that limited the damage are worth keeping; things that worked by chance are risks.
8. Write the follow-up actions. Each has one owner, a due date, a way to tell it is done, and the cause it addresses. Ask the user with `ask_user` for owners and dates; never assign them yourself.
9. Write the document in this order: summary of a few sentences, impact, timeline, causes and contributing factors, what went well, actions, open questions.
10. Check every time, number and quoted statement in the draft against its source, and remove names where a role conveys the same information.
11. Save the draft with `write_file` at the location the user names and give it to them for review. Publishing or circulating it is their decision; confirm with `ask_user` first.

## Pitfalls

- Write about systems and decisions, not about who erred — people who fear blame stop reporting what really happened.
- Do not stop at "human error" as a cause — ask what allowed one person's action to cause an outage.
- Never invent a time or a number to complete the timeline — a postmortem with one fabricated fact loses all its credibility.
- Do not list actions without owners and dates — unowned actions are not done and the incident repeats.
- Remove customer data, credentials and internal addresses from pasted logs — postmortems are widely shared.
- Do not let hindsight colour the timeline — record what responders knew at each moment, not what is known now.
