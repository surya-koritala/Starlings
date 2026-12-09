---
name: terraform-change-review
description: Review an infrastructure-as-code change from its plan for destruction, drift, cost and exposure.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [run_command]
---

# Terraform change review

Review an infrastructure change by reading what the plan will really do to live resources, not only what the code diff says.

## Procedure

1. Read the change with `git_diff` and the project's guides (AGENTS.md, CONTRIBUTING.md) for its module layout, naming, tagging and review rules. Identify which environments and state files the change touches.
2. Run the formatter in check mode and the validate command through `run_command`. Run the project's linter and policy scanner when they are configured.
3. Obtain a plan. Prefer the plan the project's pipeline already produced. To produce one locally, confirm the workspace and credentials with the user first, then run the plan command saving it to a file. Planning reads live infrastructure and takes a state lock, so ask before running it against production.
4. Render the saved plan in machine-readable form and count the actions: creates, in-place updates, replacements and destroys. Any count that the code diff does not explain needs an answer.
5. Examine every destroy and every replacement:
   - which argument forces the replacement;
   - whether the resource holds data (databases, disks, buckets, queues, key material);
   - whether its identity is referenced elsewhere (addresses, names, certificates);
   - whether a rename could be expressed as a state move instead of destroy and create.
6. Look for drift: changes in the plan to resources the diff does not touch mean live infrastructure differs from the code. Report them separately; applying would silently revert someone's manual change.
7. Check exposure and access in the changed resources: network rules open to every address, public storage, wildcard actions or principals in access policies, encryption turned off, logging removed.
8. Check secret handling: no credential in the code or variable files, sensitive outputs marked as such, and the awareness that the state file stores secret values in clear text.
9. Check version pinning: provider and module versions constrained, the dependency lock file updated in the same change, and no module pulled from a movable reference.
10. Estimate the cost and capacity effect of new or resized resources from the provider's published pricing, or with a cost tool when the project has one.
11. Report: a summary of the actions, each risk with the resource address and the plan lines that show it, and questions for the author. Do not run apply, destroy, import or any state-editing command; those belong to the user or the pipeline and need explicit approval through `ask_user`.

## Pitfalls

- Never approve from the code diff alone — a one-line change can replace a database, and only the plan shows it.
- Do not treat a replacement as an update — it destroys the resource and its data, then creates an empty one.
- Never apply a plan other than the one that was reviewed — a fresh plan may differ because the infrastructure moved.
- Do not paste plan output containing secret values into a report or a review comment — mask them.
- Do not edit the state by hand to make a plan look clean — state surgery without a backup can orphan live resources.
- Do not ignore drift — it means someone changed production outside the code, and the reason matters.
