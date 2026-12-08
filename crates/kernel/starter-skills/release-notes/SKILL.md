---
name: release-notes
description: Draft release notes for users from the changes merged since the last release.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file, edit_file, run_command]
---

# Release notes

Draft notes that tell users what a release changes for them and what they must do to upgrade.

## Procedure

1. Find the release process. Read the guides that exist (CONTRIBUTING.md, AGENTS.md, CLAUDE.md, a release or maintainer guide) and the last few published release notes. Use their structure and tone.
2. Find the previous release. Use `run_command` only for read-only git queries, such as listing tags or describing the current commit. If the boundary is unclear, ask the user which release to start from.
3. Collect the changes since that release: commit subjects and bodies from a read-only log query, merged change descriptions if you can read them, and the unreleased section or fragments of the changelog. Where a changelog exists, it wins, because maintainers already wrote it for users.
4. Sort each change by what users care about:
   - breaking changes and required upgrade steps;
   - new features;
   - fixes;
   - deprecations and removals;
   - security fixes;
   - internal work (refactors, tests, build), usually left out or summarized in one line.
5. Write each item as one plain sentence about its effect on users. Combine commits that belong to one change. Keep references such as issue or change numbers only when they appear in the source material.
6. Put breaking changes and upgrade steps first, with the exact action each user must take.
7. Deliver the draft in your reply. Write it to a file with `write_file` or `edit_file` only when the user or the release process asks for a file.
8. Check the draft against the collected list: every user-visible change appears once, and nothing in it is invented.

## Pitfalls

- Do not create tags, push, publish or create a release — those steps are the maintainer's decision.
- Never judge a change's impact from its title alone — read the diff or ask.
- Do not name or credit people unless past notes do — follow the project's practice.
- Leave out changes that were reverted before the release — they never shipped.
- Mark items you are unsure of for the maintainer — a confident wrong note is worse than an open question.
