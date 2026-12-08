---
name: dependency-update
description: Upgrade a dependency by reading its changelog, updating the lockfile, fixing breakage and testing.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [edit_file, apply_patch, run_command]
---

# Dependency update

Move one dependency to a new version and leave the project working.

## Procedure

1. Read the guides that exist (CONTRIBUTING.md, AGENTS.md, CLAUDE.md) and any dependency policy: update-bot configuration, allowed licenses, pinning rules. Follow them.
2. Identify the dependency, its current version and the target version. Find where it is declared: the package manifest, any shared manifest, and the lockfile. Use `grep` to find where the code uses it.
3. Run the build and the tests with `run_command` before changing anything, and note any failures that already exist. Without this baseline you cannot tell which failures the upgrade caused.
4. Read the dependency's changelog, release notes and migration guide for every version between current and target, using `web_fetch` on its official pages. List:
   - breaking changes and changed defaults;
   - deprecations and removals;
   - new minimum platform or language versions;
   - security fixes.
5. Check what else moves with it: transitive dependencies, peer requirements, and other packages that constrain the same dependency.
6. Change the version in the manifest with `edit_file`. Then update the lockfile with the package manager's own command through `run_command`, limited to this one dependency. Avoid commands that upgrade everything.
7. Build and run the tests. Fix breakage in the project's code with `edit_file` or `apply_patch`, guided by the migration notes. Replace deprecated calls that the notes name.
8. Run the linters, the full test suite, and any license or known-vulnerability checks the project uses.
9. Re-read the change with `git_diff`, including what changed in the lockfile.
10. Report the old and new version, the notable changes with links to their source, the code changes made, and the test results compared with the baseline.

## Pitfalls

- Update one dependency per change when possible — a combined bump hides which one broke something.
- Never hand-edit a lockfile — regenerate it with the package manager so resolution and checksums stay consistent.
- Follow the migration guide's path instead of jumping several major versions at once — each step's notes assume the one before.
- Check the exact package name and source before adding or changing one — look-alike names are a known attack.
- Do not silence new deprecation warnings — they are the next upgrade's breakage.
- Review install scripts of unfamiliar packages before running them — they execute with your permissions.
