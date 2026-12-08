---
name: write-docs
description: Write or update docs such as a README, guide or API reference so they match the current code.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [edit_file, write_file, run_command]
---

# Write documentation

Write documentation that is true for the code as it is now, for one named kind of reader.

## Procedure

1. Name the reader and their task: a new user installing, a user looking up an option, a contributor changing code. Write for that reader.
2. Read the existing documentation: README, the docs directory, the style of API comments, and the guides that exist (CONTRIBUTING.md, AGENTS.md, CLAUDE.md). Follow their structure, headings, tone, and any docs build or style rules.
3. Find the source of truth for every fact you will write: the code, configuration defaults, command-line help output and tests. Use `read_file` and `grep`. Run help commands with `run_command` when they are safe and read-only.
4. Update existing pages before adding new ones. Search with `grep` for every place that mentions the changed behaviour, so no stale copy remains.
5. Write the content:
   - start with what the thing does and when to use it;
   - give the shortest working example first, then the options;
   - copy exact names, flags and defaults from the code;
   - say what can go wrong and how the reader can tell.
6. Make every example correct. Run it with `run_command` when possible, or check each name and flag against the code.
7. Use `edit_file` for existing pages and `write_file` for new ones. Link a new page from the place readers will look for it.
8. Verify: build the docs or run the docs checks if the project has them, check the links you added, and re-read the change with `git_diff`.

## Pitfalls

- Never document behaviour you have not found in the code — plausible but wrong docs are worse than none.
- Do not copy one explanation into several pages — link to a single place so copies cannot drift.
- Keep internal details out of user docs — they change without notice.
- Put no real secrets, tokens, internal hostnames or personal data in examples — use obvious placeholders.
- Use the project's terms the same way every time — readers search for exact words.
