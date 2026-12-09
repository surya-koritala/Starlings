---
name: goal-setting-okrs
description: Draft objectives and measurable key results for a team or person, with baselines and owners.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file]
---

# Goal setting with objectives and key results

Write a small set of objectives with key results that measure progress toward them, so the user can tell at any point whether the goals are on track.

## Procedure

1. Ask the user with `ask_user` for the period, the larger goals or strategy these should serve, and the team's capacity.
2. Review any previous goals and their outcomes with `read_file` to see what was achieved and what carried over.
3. Draft three to five objectives: qualitative, inspiring, and each tied to a larger goal.
4. For each objective, write two to four key results that are outcomes, not tasks, each with a metric, a baseline, a target and a source of the data.
5. Check each key result: could it be met while the objective fails? If so, add a balancing result.
6. Separate committed goals that must be met from stretch goals, and label them.
7. Assign one owner per key result.
8. Set the check-in rhythm and the scoring method at the end of the period.
9. Write the set with `write_file` and ask the user to review the targets with the people who own them.

## Pitfalls

- Do not use activities as key results — "launch a feature" measures effort, not outcome.
- Measure the baseline before setting a target — targets set without one are guesses.
- Keep the set small — too many goals means no priority.
- Do not link goals to pay or ratings without the user's decision — that changes how people set targets.
