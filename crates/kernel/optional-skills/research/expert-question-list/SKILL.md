---
name: expert-question-list
description: Prepare a focused question list for an expert interview, ordered and tied to decisions.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file]
---

# Expert question list

Prepare questions that make the most of limited time with an expert, by asking only what research cannot answer and tying each question to a decision.

## Procedure

1. Ask the user with `ask_user` for the goal of the conversation, the expert's background, the time available, and any confidentiality limits on what may be shared.
2. Do the homework first: search with `web_search` and read with `web_fetch` the expert's public work and the basic facts of the topic, so no question asks what is already public.
3. List the decisions or uncertainties the user faces, and for each, what the expert's knowledge could change.
4. Draft questions per decision, open-ended and neutral, asking for experience and examples rather than opinions on the user's idea.
5. Add follow-up prompts under key questions: "what happened next", "how often", "what would change your view".
6. Order the list: a short context-setting opener, the highest-value questions early, sensitive ones later, and a closing question asking what was missed and who else to talk to.
7. Mark each question as must-ask or optional and estimate the time for the must-ask set.
8. Write the list with `write_file`, with a one-paragraph briefing on the expert and the topic at the top.

## Pitfalls

- Do not ask leading questions — "wouldn't you agree" produces agreement, not information.
- Avoid asking for confidential information about the expert's employer or clients — it puts them at risk.
- Ask about past behaviour, not predictions — what people did is more reliable than what they would do.
- Keep the must-ask set to the time available — long lists get rushed.
- Where the topic is legal, medical or financial, note that the user acts on advice from their own qualified professional.
