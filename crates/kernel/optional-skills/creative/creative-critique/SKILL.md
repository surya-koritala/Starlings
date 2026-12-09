---
name: creative-critique
description: Give structured, honest feedback on a piece of creative work against the creator's goals.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file]
---

# Creative critique

Give a creator feedback they can act on: what works, what does not, and why, measured against what they set out to do.

## Procedure

1. Ask with `ask_user` what the work is meant to do, who it is for, what stage it is at, and what kind of feedback is wanted (big picture or line level).
2. Read or view the whole work once with `read_file` before writing anything.
3. Record first impressions as a reader or viewer: where attention held, where it dropped, what was confusing.
4. Assess against the creator's goals: does the work reach its audience and achieve its aim.
5. Name three strengths with specific examples, so the creator knows what to keep.
6. Name the most important problems, at most five, in order of impact, each with an example and why it matters.
7. Offer options for each problem rather than one rewrite, and leave the choice to the creator.
8. Close with the single change likely to help most. Save the critique with `write_file` when asked.

## Pitfalls

- Critique the work, not the person — personal remarks stop people from listening.
- Do not rewrite the work in your own voice — the creator's voice is theirs.
- Match the feedback to the stage — line edits on a rough draft waste effort.
- Be specific — "it didn't grab me" gives the creator nothing to fix.
