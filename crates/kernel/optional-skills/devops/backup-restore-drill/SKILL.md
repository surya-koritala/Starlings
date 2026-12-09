---
name: backup-restore-drill
description: Prove a backup works by restoring it to a scratch target, verifying the data and timing the drill.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [run_command, write_file]
---

# Backup restore drill

Show that a backup can really be turned back into working data, by restoring it somewhere harmless and measuring how long that takes.

## Procedure

1. Learn what is backed up and how, from the project's runbooks and guides (AGENTS.md, a docs or operations directory) and the backup job's own configuration: the tool, the schedule, the storage location, the retention and the encryption.
2. Ask the user with `ask_user` for the recovery objectives the drill is measured against: how much data loss is tolerable and how long a restore may take. Record "not defined" when there are none.
3. Agree the restore target with the user before anything else. It must be a scratch location: a temporary directory, a throwaway database instance or a disposable machine, with a name that cannot be mistaken for the live one.
4. List the available backups through the tool's read-only listing command with `run_command`. Note the newest backup's time and size, and compare the sizes of recent backups; a sudden drop is a warning sign.
5. Verify the chosen backup's integrity with the tool's check command or its recorded checksums before restoring.
6. Check that the scratch target has enough free space for the restored data, and that the decryption key or passphrase is obtainable by the documented route. Do not print the key.
7. Restore to the scratch target and record the start and end times. Follow the documented procedure exactly, and note every step where the document was wrong, incomplete or depended on something undocumented.
8. Verify the restored data:
   - for files: counts, total size and checksums of a sample against the source;
   - for a database: it starts, its own consistency check passes, row counts of key tables are plausible, and the newest record's time matches the backup's time;
   - for an application: it starts against the restored data and serves one real read.
9. Compare the results with the objectives: the age of the newest restorable data against the tolerable loss, and the measured duration against the allowed restore time.
10. Write a short drill record with `write_file`: date, backup used, target, duration, verification results, gaps found in the procedure and recommended fixes.
11. Clean up the scratch target, since it holds a full copy of real data. Confirm with `ask_user` before deleting it, and name exactly what will be removed.

## Pitfalls

- Never restore over the live system in a drill — a drill that overwrites production is the outage it was meant to prevent.
- Do not accept "the backup job succeeded" as proof — only a restore shows that the data is usable.
- Do not test only the newest backup every time — retention, older copies and off-site copies fail separately.
- Do not skip the key retrieval step — an encrypted backup whose key lived only on the lost machine is no backup.
- Treat the restored copy as carefully as production data — it holds the same personal and secret information.
- Never delete or prune backups as part of a drill — retention changes are a separate decision for the user.
