---
name: podcast-episode-outline
description: Outline a podcast episode with segments, questions, timing and an intro and outro script.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file]
---

# Podcast episode outline

Plan an episode so the host knows the arc, the timing and the questions before recording.

## Procedure

1. Ask with `ask_user` for the show's format, the episode topic, guests, target length, and the audience.
2. Research the topic or guest with `web_search` and `web_fetch`, and note facts with their sources for the host to check.
3. Write the episode's promise: one sentence on what listeners will get.
4. Plan segments with times: cold open or hook, intro, two to four main segments, any recurring feature, and outro.
5. For interviews, write open questions grouped by segment, from easy to deep, with a follow-up for each key question.
6. Script the intro and outro lines, including credits and calls to action the user specifies.
7. Note any sponsor read spots, sound cues and segments that can be cut if time runs short.
8. Save the outline with `write_file`.

## Pitfalls

- Verify facts about guests before the recording — a wrong biography detail on air is awkward to correct.
- Avoid yes/no questions — they produce short, flat answers.
- Plan for overrun — mark what to cut so the edit is quick.
- Sponsor and disclosure wording comes from the user — advertising disclosure rules apply.
