---
name: recurring-task
description: Set up a prompt that runs on a schedule, with a clear deliverable and a way to stop it.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [schedule_job, write_file]
---

# Recurring task

Turn a repeated request into a scheduled job that produces the same kind of result each run and can be paused or removed.

## Procedure

1. Write down what the job delivers each run: one concrete output, such as a summary file, a report in a named location or a message. A job without a deliverable cannot be checked.
2. Agree the schedule with `ask_user`: frequency, time of day, time zone, and whether it has an end date or runs until stopped.
3. Write the job's prompt so it stands alone. It must name its inputs (paths, URLs, queries), the steps, the output format and where the output goes, because a scheduled run starts with no memory of how it was set up.
4. State in the prompt what to do when there is nothing new and when an input is missing: say so in the output and finish, without inventing content.
5. Limit the prompt to actions the user has approved for unattended runs. Anything that sends, publishes, pays or deletes must be left as a draft for the user unless they explicitly approved it for this job.
6. Run the prompt once by hand and show the user the result. Adjust until the output is what they want.
7. Create the job with `schedule_job`, giving it a name that says what it does.
8. Record the job with `write_file` in a note the user can find: its name, schedule, deliverable, output location and how to stop it.
9. Tell the user how to pause, change and remove the job, and when the first scheduled run will happen.
10. After the first scheduled run, read its output with `read_file` and confirm it matches the trial run.

## Pitfalls

- Never schedule a prompt that depends on context from the setup — the scheduled run sees only the prompt text.
- Pick the lowest frequency that serves the need — every run costs time and money and adds output to read.
- Have each run write to a dated or appended output, not one overwritten file — history is how a bad run gets noticed.
- Give every job a stop condition or a review date — forgotten jobs run and spend indefinitely.
- Do not schedule unattended actions that change shared systems without explicit approval — nobody is watching when they go wrong.
