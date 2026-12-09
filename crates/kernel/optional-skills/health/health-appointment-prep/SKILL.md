---
name: health-appointment-prep
description: Prepare notes and questions for a health appointment; organising help only, not medical advice.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file]
---

# Health appointment preparation

Help the user arrive at a health appointment with organised information and clear questions. This is not medical advice: diagnosis and treatment decisions belong to the user and a qualified health professional.

## Procedure

1. Ask the user with `ask_user` what the appointment is for, what they most want to come away with, and how much detail they wish to share.
2. Help them write a short timeline of the concern in their own words: when it started, how it has changed, what makes it better or worse.
3. List current medicines, supplements and doses as the user reports them, plus known allergies.
4. Note relevant history the user chooses to share: past conditions, procedures and family history.
5. Draft questions, most important first, such as what the possible causes are, what tests are suggested and why, what the options are with their benefits and risks, and what signs mean they should seek help sooner.
6. Add practical questions: costs or coverage, follow-up timing, and who to contact with questions.
7. If they want background reading, find reputable public health sources with `web_search` and link them, without interpreting their case.
8. Write a one-page summary with `write_file` that the user can bring or share.

## Pitfalls

- Never suggest a diagnosis, a dose or a change to treatment — that belongs to a qualified professional.
- If the user describes severe or sudden symptoms, tell them to contact emergency services or a professional now, before any preparation.
- Use the user's words for symptoms — rewording can change meaning.
- Keep the file private and minimal — health information is sensitive.
