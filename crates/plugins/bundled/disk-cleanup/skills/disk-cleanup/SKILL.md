---
name: disk-cleanup
description: Measure what takes space under a directory and remove regenerable data only with approval.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [run_command, delete_file]
---

# Disk cleanup

Show where the space goes, then free it by removing only what can be rebuilt or downloaded again, each removal approved by the user.

## Procedure

1. Settle the directory to inspect. Default to the workspace; ask with `ask_user` before looking at anything outside it.
2. Measure with read-only commands through `run_command`: `du -sh` on the top-level entries sorted by size, `df -h` for the volume, and `find` for files above a size the user cares about. Report sizes in human units.
3. Sort what was found into classes:
   - regenerable: build outputs (`target`, `dist`, `build`, `.next`), dependency folders (`node_modules`, `.venv`, `vendor` when a lock file restores it), tool caches (`__pycache__`, `.pytest_cache`, `.gradle`, `.cache`);
   - logs and temporary files older than a week;
   - user data: everything else, which is never proposed for removal.
4. Check each candidate before proposing it: the regenerating file exists (lock file, build script), it is not tracked by version control (`git ls-files` on it returns nothing), and no running process uses it.
5. Present a table: path, class, size, how it comes back. Give the total that would be freed.
6. In report-only mode stop here.
7. Ask with `ask_user` which groups to remove. Remove exactly those with `delete_file` or `run_command` (`rm -r` on the listed paths only), one approval per call as the gate asks.
8. Measure again and report the space freed and anything that could not be removed, with the reason.

## Pitfalls

- Never remove user data, version-control directories or anything outside the confirmed directory — those cannot be regenerated.
- Never use a wildcard or a path computed from command output in a removal — a mistaken expansion deletes the wrong tree.
- Do not remove a dependency folder whose lock file is missing — it may not be possible to restore the same versions.
- Prefer the project's own clean command (`cargo clean`, `npm run clean`) when it exists — it knows what it owns.
