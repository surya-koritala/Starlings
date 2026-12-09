---
name: feature-flag-rollout
description: Ship a change behind a feature flag with staged exposure, monitoring and planned removal.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [edit_file, run_command, write_file]
---

# Feature flag rollout

Release a code change behind a flag, expose it to users in stages, and remove the flag once the change is settled.

## Procedure

1. Find the project's flag system and conventions with `grep` and `read_file`, and follow them.
2. Name the flag after the change, set its default to off, and record an owner and a removal target.
3. Wrap the new code path with `edit_file` at as few points as possible, keeping the old path unchanged.
4. Write tests through `run_command` for both flag states, and for switching while requests are in flight where that matters.
5. Define success and guardrail metrics and confirm they can be split by flag state.
6. Plan stages: internal users, a small share, larger shares, everyone, with how long each lasts.
7. Ask the user with `ask_user` before each production change in exposure.
8. At each stage compare metrics between flag states, and turn the flag off at once if a guardrail breaks.
9. When fully rolled out and stable, remove the flag and the old path with `edit_file`, and run the tests.
10. Note the rollout and removal in the changelog or the decision log with `write_file`.

## Pitfalls

- Do not leave flags in place for months — old flags multiply untested code paths.
- Keep flag checks out of hot loops — evaluate once per request.
- Avoid flags that depend on other flags — combinations become untestable.
- Database changes cannot be turned off with a flag — make them backward compatible first.
