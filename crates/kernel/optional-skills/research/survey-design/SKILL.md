---
name: survey-design
description: Design a questionnaire with clear questions, unbiased wording, a sample plan and an analysis plan.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file]
---

# Survey design

Build a questionnaire that measures what the user needs to know, with questions that respondents read the same way and answers that can be analysed.

## Procedure

1. Ask the user with `ask_user` for the decisions the survey will inform, the target population, how respondents will be reached, and any ethics or consent rules that apply.
2. List the specific things to measure and, for each, the analysis that will use it. Drop any question with no planned use.
3. Reuse validated question sets for established constructs when they exist, citing their source.
4. Write each question in plain words, about one thing only, with a clear time frame, and without leading wording.
5. Choose answer formats: balanced rating scales with labelled points, complete and exclusive options with "other" and "prefer not to say" where needed.
6. Order questions from general to specific, keep sensitive and demographic items late, and randomise option order where order could bias choice.
7. Add a consent statement, the purpose, expected length, and how data will be stored and used.
8. Plan the sample: size needed for the precision wanted, how respondents are drawn, and how non-response will be checked.
9. Pilot with a few people from the population, ask what each question meant to them, and revise.
10. Write the questionnaire and an analysis plan with `write_file`.

## Pitfalls

- Avoid double-barrelled questions — an answer to two things at once cannot be interpreted.
- Do not draw population conclusions from a self-selected sample — say what group the results describe.
- Keep it short — completion and answer quality fall with length.
- Collect only the personal data needed — every extra field is a privacy risk.
- Write the analysis plan before collecting data — post-hoc slicing finds patterns in noise.
