---
name: interview-synthesis
description: Synthesise interview notes or transcripts into evidence-backed themes and findings.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file, create_file]
---

# Interview synthesis

Turn a set of interviews into findings that are traceable to what participants actually said, separating observation from interpretation.

## Procedure

1. Ask the user with `ask_user` for the research questions, the participant list with relevant attributes, and the consent terms for quoting.
2. Read each transcript or note set with `read_file`. Replace names and identifying details with participant codes before writing anything.
3. Break each interview into excerpts: one observation per excerpt, kept with its participant code and location.
4. Tag excerpts with codes describing what is said (a need, a pain, a workaround, a belief), adding codes as new patterns appear; keep a codebook with definitions in a file made with `create_file`.
5. Recode early interviews once the codebook is stable.
6. Group codes into themes that answer the research questions, and count how many participants support each theme, not how many excerpts.
7. Look actively for disconfirming evidence and for differences between participant groups.
8. For each finding write: the statement, the number of participants supporting it, two or three short quotes, and the implication.
9. Mark what is observed versus what is inferred, and list open questions the interviews could not answer.
10. Write the synthesis with `write_file`: findings ranked by evidence strength, the codebook, and a method note.

## Pitfalls

- Do not present counts as percentages of a population — a small qualitative sample does not estimate prevalence.
- Never quote a participant beyond what their consent allows — quotes can identify people.
- Watch for the loudest interview dominating — weight by participants, not vividness.
- Separate what people say they do from what they were seen to do — the two often differ.
- Keep the link from each finding to its excerpts — unsupported findings cannot be checked.
