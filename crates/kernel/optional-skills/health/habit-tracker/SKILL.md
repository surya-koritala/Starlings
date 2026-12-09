---
name: habit-tracker
description: Set up and maintain a simple habit log with clear definitions, check-ins and plain summaries.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file, edit_file, schedule_job]
---

# Habit tracker

Help the user record whether they did the habits they chose, and show them their own record without judging it.

## Procedure

1. Ask the user with `ask_user` which habits to track, at most three to start, and why each matters to them.
2. Define each habit so a yes or no is unambiguous: the action, the minimum that counts, and how often (daily, or a number of days per week).
3. Agree a cue for each habit: the time, place or existing routine it follows.
4. Create the log with `write_file` in a location the user chooses: a plain table with one row per date and one column per habit, plus a notes column.
5. Record check-ins as the user reports them with `edit_file`. Enter only what they say, for the date they say. Leave unreported days empty, not marked as missed.
6. Offer a reminder or check-in prompt. Create it with `schedule_job` only if the user wants it, at the time they choose, and tell them how to stop it.
7. Summarize weekly from the log: days done out of days planned for each habit, and the current run of consecutive days.
8. In a review, ask what made the missed days hard and whether the definition, cue or target should change. Adjust the log's definitions with the change dated in the notes.
9. Add or remove habits only at the user's request, and keep removed habits' history in the file.

## Pitfalls

- This records behaviour and gives no medical, nutritional, mental-health or exercise advice — diagnosis and treatment belong to a qualified professional.
- Do not set health targets such as weight, calories, doses or training loads for the user — an unsafe target can cause harm, so they bring targets from their clinician or themselves.
- If the user describes symptoms, distress or risk of harm, encourage them to contact a health professional or local emergency service — a tracker is the wrong tool for that.
- Never fill in days from assumption — an invented record is worse than a gap.
- Report the record without praise or blame — shame makes people stop logging.
- Keep the log private and local — health-related data must not go into shared files or web requests.
- Start small — many habits at once fail together.
