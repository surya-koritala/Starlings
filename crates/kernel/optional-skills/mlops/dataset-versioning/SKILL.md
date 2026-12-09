---
name: dataset-versioning
description: Version datasets so each model and result points to an exact, retrievable data snapshot.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [run_command, create_file]
---

# Dataset versioning

Give every dataset state an identifier and a checksum so that training, evaluation and reports always name the exact data they used.

## Procedure

1. Inventory datasets with `glob` and the user's answers: where each lives, its size, who changes it, and how often.
2. Choose a mechanism that fits the size and team: content-addressed storage tools that pair with the code repository, object storage with immutable versioned prefixes, or table formats with snapshots. Ask the user with `ask_user` before adding a new tool or service.
3. Define the version identifier and a manifest per version: file list with checksums, record counts, schema, source and build script revision.
4. Write the build step with `create_file` so a version is produced by a script from named inputs, never by hand edits.
5. Make versions immutable: a fix produces a new version with a changelog entry, never an overwrite.
6. Record the dataset version in every training and evaluation run configuration.
7. Add a verification command, run through `run_command`, that recomputes checksums and compares them with the manifest.
8. Document how to fetch a given version and how to see the differences between two versions in counts and schema.
9. Set a retention rule with the user for old versions, keeping any version referenced by a released model.

## Pitfalls

- Never store large data directly in the code repository — clones become slow and history cannot be cleaned easily.
- Do not reuse a version name for changed contents — results attributed to it become wrong.
- Version the splits, not only the raw data — a re-split changes every score.
- Keep personal data out of immutable stores unless deletion requests can still be honoured — check this with the user.
- Ask the user before deleting any old version — a released model may depend on it.
