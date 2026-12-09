---
name: design-brief
description: Write a design brief for a visual project covering goal, audience, constraints and deliverables.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file]
---

# Design brief

Write a brief a designer can start from without a meeting: why the work exists, for whom, what it must contain and how it will be judged.

## Procedure

1. Collect inputs with `ask_user` when missing: the project, the problem it solves, the audience, deliverables and formats, the deadline, budget range, and existing brand assets.
2. Read any brand guide, earlier work or competitor examples the user supplies with `read_file`.
3. State the objective in one sentence and the single message the audience should take away.
4. Describe the audience: who they are, where they will see the work, and what they already believe.
5. List mandatory elements (logo, copy, legal lines, sizes) and hard constraints (colours, fonts, accessibility contrast, print or screen).
6. Describe the desired tone with three adjectives and one "not this" adjective, plus two or three references with what to take from each.
7. List deliverables with format, size and quantity, and the review rounds and dates.
8. Define success: how the user will judge the result.
9. Write the brief with `write_file` on one or two pages and ask the user to confirm it before it goes to anyone.

## Pitfalls

- Do not prescribe the solution — a brief that dictates the layout wastes the designer's skill.
- References must be labelled as inspiration, not as work to copy — copying others' designs infringes their rights.
- State accessibility needs up front — retrofitting contrast and text size is expensive.
- Do not send the brief to anyone without the user's approval — budgets and plans are confidential.
