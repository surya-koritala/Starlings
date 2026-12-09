---
name: systematic-review-protocol
description: Draft a systematic review protocol with question, search strategy, criteria and bias assessment.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file]
---

# Systematic review protocol

Write the plan for a systematic review before any screening starts, so that the review is reproducible and its choices are not driven by its results.

## Procedure

1. Ask the user with `ask_user` for the review question, the field, and whether the protocol will be registered with a public registry.
2. Structure the question with a framework suited to the field, such as population, intervention, comparison and outcome for interventions.
3. Define inclusion and exclusion criteria: study designs, populations, settings, languages, publication types and date range, each with a reason.
4. Choose databases and other sources (registries, preprint servers, grey literature), and check access with the user.
5. Draft the search strategy per database: concept blocks joined by AND, synonyms and controlled vocabulary joined by OR. Test recall against a set of known relevant papers found with `web_search`.
6. Describe screening: title and abstract, then full text, with two independent reviewers and a rule for disagreements.
7. Define the data extraction form: study details, participants, methods, outcomes, results and funding.
8. Choose a risk-of-bias tool suited to the study designs and describe how it will be applied.
9. Plan synthesis: when a meta-analysis is appropriate, the effect measures and model, heterogeneity checks, and the narrative approach otherwise.
10. Plan reporting against the field's reporting guideline, and write the protocol with `write_file`, with a version and a list of planned amendments rules.

## Pitfalls

- Fix the criteria before screening — changing them after seeing studies biases the result.
- Test the search on known papers — a search that misses them misses others.
- Record every search exactly as run, with the date it was run, for each database — the review must be repeatable.
- For health topics, say that conclusions and any clinical use belong to the user and qualified professionals — a protocol is not medical advice.
- Plan for unpublished studies — positive results reach journals more often.
