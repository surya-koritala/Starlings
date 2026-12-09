---
name: content-calendar
description: Plan a dated content calendar from goals, themes and capacity, with owners and statuses.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file]
---

# Content calendar

Build a publishing plan the user can actually keep to, where every item has a purpose, a date, an owner and a status.

## Procedure

1. Ask the user with `ask_user` for the goal (awareness, signups, community), the audience, the channels, the period to plan, and how many pieces they can really produce per week.
2. Collect fixed dates in the period: launches, events, holidays relevant to the audience, and blackout days.
3. Review what exists: read past calendars and performance notes with `read_file`, and list content that can be reused or updated.
4. Choose three to five themes that serve the goal, and set a rough share for each.
5. Set the cadence per channel from capacity, not ambition, and leave at least one free slot per week for timely items.
6. Fill the calendar. Each row has the date, channel, theme, working title, format, the call to action, the owner, the due date for the draft, and a status.
7. Place items tied to fixed dates first, then spread themes so no week is a single theme.
8. Plan reuse: for each main piece, list the shorter derived items and their channels.
9. Check the load: count items per owner per week and compare with stated capacity. Remove items until it fits.
10. Write the calendar with `write_file` in the format the user works in (a table in Markdown or CSV) and note how the result will be measured against the goal.
11. Give the calendar to the user for approval. Scheduling or publishing items is done only on their explicit instruction.

## Pitfalls

- Plan to capacity — an overfull calendar is abandoned in the second week.
- Do not schedule or publish anything automatically — a queued post can go out after events have made it inappropriate.
- Tie every item to the goal — content without a purpose consumes the capacity of content with one.
- Use the real current date from the system or the user — a calendar built from an assumed date is shifted throughout.
- Review queued items when news breaks — tone that was fine at planning can be wrong at publishing.
- Record results beside each item — the next calendar should be built from what worked.
