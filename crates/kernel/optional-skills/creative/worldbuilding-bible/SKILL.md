---
name: worldbuilding-bible
description: "Build a consistent reference document for a fictional world: places, history, rules and cultures."
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file, edit_file]
---

# Worldbuilding bible

Collect a fictional world's facts into one organized reference so writers and designers stay consistent.

## Procedure

1. Read existing material with `read_file` (drafts, notes, maps) and ask with `ask_user` for the genre, tone and intended use (novel, game, campaign).
2. Extract every stated fact into categories: geography, history and timeline, peoples and cultures, politics, economy, magic or technology rules, religion, and language notes.
3. Write the core rules first: what is possible, what it costs, and what is forbidden. Rules with costs create stories.
4. Build a timeline of major events in order, marking uncertain dates.
5. Give each place and group a short entry: what it is, what it wants, its conflicts, and one sensory detail.
6. Flag contradictions in the source material in a separate list for the user to resolve, citing where each version appears.
7. Add a glossary of invented names with pronunciation and a one-line meaning.
8. Write the bible with `write_file`, or extend the existing one with `edit_file` after approval.

## Pitfalls

- Do not silently resolve contradictions — the author decides which version is canon.
- Keep invented facts marked as suggestions — an assistant's additions must not pass as the author's decisions.
- Prefer depth where the story goes — detail nobody visits wastes effort.
- Avoid borrowing named cultures, places or systems from existing franchises — it raises rights issues.
