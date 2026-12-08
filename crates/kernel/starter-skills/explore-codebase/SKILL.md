---
name: explore-codebase
description: Map an unfamiliar repository's layout, build and test commands, conventions and where features live.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: []
---

# Explore a codebase

Build an accurate map of a repository before changing it or answering questions about it. This skill only reads.

## Procedure

1. Read the top-level files first: README, CONTRIBUTING.md, AGENTS.md, CLAUDE.md, architecture or design documents, and the license. Use `list_directory` on the root.
2. Identify the languages and the build system from manifest and build files. Note any pinned toolchain or runtime versions.
3. Find the build, test, lint and run commands in the guides, task-runner files, package scripts and CI configuration. The CI configuration shows what is actually enforced.
4. Map the layout with `list_directory` and `glob`: source, tests, documentation, scripts, configuration, generated code and vendored code. Note which directories are generated or vendored so nobody edits them by hand.
5. Find the entry points: main functions, binaries, server start-up, command-line definitions, public library exports and request handlers.
6. Learn the conventions from the code, not from assumptions: naming, error handling, logging, configuration loading, test layout and fixtures. Read two or three representative files in full.
7. To locate a feature, `grep` for user-visible strings such as command names, flags, messages, routes and configuration keys, then follow the calls inward with `read_file`.
8. Check work in progress with `git_status` and recent entries in the changelog.
9. Report a short map:
   - the project's purpose in one sentence;
   - how to build, test, lint and run it, with exact commands and the file each came from;
   - the directory layout, one line per important directory;
   - the entry points and where the asked-about feature lives, with file paths;
   - conventions to follow, and open questions.

## Pitfalls

- Cite the file each fact came from — a map without sources cannot be checked.
- Do not run build or install commands while exploring — they change files and can take long; report them instead.
- Do not assume the README is current — confirm commands against the CI configuration and scripts.
- Skip generated, vendored and dependency directories when searching — they drown out the project's own code.
- Leave the working tree exactly as you found it — exploration must not leave changes behind.
