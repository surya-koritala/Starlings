---
name: changelog-entry
description: Add a user-facing changelog entry for a change, in the format the changelog already uses.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [edit_file, write_file]
---

# Changelog entry

Record a change in the project's changelog so users learn what changed for them.

## Procedure

1. Find how the project records changes. Look for CHANGELOG.md, CHANGES, HISTORY or NEWS files, a directory of change fragments, and instructions in CONTRIBUTING.md, AGENTS.md or CLAUDE.md. Those instructions win over anything here.
2. If the project keeps no changelog, ask the user before creating one. If they agree and name no format, create CHANGELOG.md with a heading for unreleased changes and a plain bullet list under it.
3. Read the most recent entries and note:
   - where unreleased changes go (a top section, a fragment file, or a release-time step);
   - the categories used and their order;
   - tense, voice, line length, and how references to issues or authors are written.
4. Understand the change from the user's request, `git_diff`, or the commit messages. Decide whether users can see it at all. Internal refactors and test-only changes usually get no entry unless the project records them.
5. Write the entry from the user's point of view: what changed, and what they need to do, if anything. Use one or two short sentences.
6. Mark breaking changes, deprecations and security fixes the way earlier entries do.
7. Add the entry with `edit_file` in the right section and category, or with `write_file` as a new fragment named like the existing fragments.
8. Re-read the result with `git_diff`. Check that only the intended section changed and that the formatting matches the neighbouring entries.

## Pitfalls

- Never edit entries of releases already published — they are a historical record.
- Describe the effect, not the implementation — users do not know internal names.
- Do not invent issue numbers, links or author names — leave them out if you do not have them.
- Do not add a version number or date for unreleased work — the release process sets them.
- Write one entry per user-visible change — a merged entry hides changes.
