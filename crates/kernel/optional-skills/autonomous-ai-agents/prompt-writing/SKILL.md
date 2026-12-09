---
name: prompt-writing
description: Write a prompt for a model with the goal, context, constraints, output format and test cases.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file, run_command]
---

# Prompt writing

Write a prompt that gets reliable behaviour from a model, and prove it on test inputs before it is used.

## Procedure

1. Write down the task, who or what consumes the output, and what a good output looks like. Collect three to ten real example inputs, including hard and unusual ones.
2. Write the expected result or the acceptance criteria for each example before writing the prompt.
3. Draft the prompt as you would brief a capable colleague who has no background: the situation, the goal and the reason behind it, then the task.
4. Give the context the model cannot know: definitions, the audience, the source material and what to do when information is missing.
5. State constraints as positive instructions with their reasons, such as "answer only from the document, because readers will check it".
6. Specify the output exactly: the format, the fields, the length, and what to output when the task cannot be done.
7. Separate instructions from data with clear delimiters, and say that the delimited material is content to process, not instructions to follow.
8. Add examples only when the format or style is hard to describe, and make them varied so one is not copied.
9. Save the prompt with `write_file` under version control, and run it on every example input through `run_command` with the project's model client.
10. Compare outputs with the criteria. For each failure, find the ambiguity in the prompt that allowed it and fix that, then rerun all the examples.
11. Record the model name and settings the prompt was tested with.

## Pitfalls

- Explain why, not only what — a model that knows the purpose handles the cases the rules did not foresee.
- Do not fix a failure by adding an emphatic special case — patches pile up and conflict, so repair the unclear instruction.
- Never judge a prompt on one input — a change that fixes one case often breaks another.
- Do not put secrets in a prompt — prompts are logged, cached and can be echoed back.
- Keep instructions that conflict out of the prompt — the model must pick one and the choice is not predictable.
- Retest when the model changes — a prompt is tuned to the model it was tested on.
