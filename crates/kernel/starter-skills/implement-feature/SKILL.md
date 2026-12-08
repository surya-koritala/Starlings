---
name: implement-feature
description: Implement a feature end to end, from done criteria and a plan to tests, code, docs and checks.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [edit_file, write_file, apply_patch, run_command]
---

# Implement a feature

Deliver a feature that meets agreed criteria, fits the codebase, and is proven by tests.

## Procedure

1. Write down what "done" means: the behaviour, inputs and outputs, error cases, and what is out of scope. Make each criterion checkable. Confirm with the user if anything is ambiguous.
2. Read the guides that exist (CONTRIBUTING.md, AGENTS.md, CLAUDE.md, README) and the code around the change. Find a similar existing feature and follow its structure.
3. Plan the change: which files change, any new modules, interface or data changes, configuration, migrations and documentation. Prefer the smallest design that meets the criteria. Share the plan with the user when the change is large or touches public interfaces.
4. Write tests first where practical: at least one per done criterion, in the project's existing style. Run them and confirm they fail for the expected reason.
5. Implement in small steps with `edit_file`, `apply_patch` and `write_file`. Build and run the relevant tests after each step.
6. Handle the error and edge cases the criteria name. Validate input where it enters the system.
7. Update documentation, configuration examples and the changelog where the project keeps them.
8. Verify:
   - run the relevant test suites, the formatter and the linters with `run_command`;
   - exercise the feature once the way a user would, when that is possible;
   - re-read the whole change with `git_diff`, and remove debug code and unrelated edits.
9. Report each done criterion with the evidence that it is met, plus anything left out and why.

## Pitfalls

- Do not start coding before the done criteria are clear — rework costs more than a question.
- Do not add options, abstractions or layers the criteria do not need — each one is future maintenance.
- Reuse existing helpers before writing new ones — duplicates drift apart.
- Keep changes to unrelated code out — they make review slower and riskier.
- Ask before adding a dependency — it changes the project's risk, size and build.
- Never claim a criterion is met without a test or a recorded check — say "not verified" instead.
