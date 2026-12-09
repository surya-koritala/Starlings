---
name: naming-brainstorm
description: Generate and screen name candidates against stated criteria, with basic conflict checks.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: []
---

# Naming brainstorm

Produce a shortlist of names that fit the brief and have passed a first screen for obvious conflicts.

## Procedure

1. Ask the user with `ask_user` what is being named, for whom, the tone wanted, the languages and markets it must work in, and any limits such as length or a required word.
2. Write the criteria as a checklist: easy to say and spell, distinct from named competitors, fits the tone, and any others the user gave.
3. List the themes to draw on: what the thing does, the benefit, a metaphor, the origin or place, and invented words.
4. Generate widely, at least thirty candidates spread over the themes and over forms such as real words, compounds, blends and coined words.
5. Screen against the checklist and cut to about ten. Say each one aloud in a sentence to test sound and ambiguity.
6. Check each remaining name for meanings or associations in the target languages with `web_search`.
7. Check for existing use: search the name with the product category, look for the matching domain and handles with `web_search` and `http_get`, and search the public trademark databases of the target markets.
8. Record what each check found, with the URL, and drop names with a direct conflict in the same category.
9. Present five or fewer finalists, each with its rationale, its risks and the check results.
10. Recommend next steps: testing with real users and a professional trademark clearance before any commitment.

## Pitfalls

- Agree the criteria before generating — without them the choice falls to whoever likes a name most.
- Do not present a web search as trademark clearance — only a qualified search and legal opinion can clear a name.
- Do not register domains, handles or anything else — purchases and registrations are the user's decision.
- Check meanings in every target language — a fine name in one language can be offensive in another.
- Keep rejected candidates and reasons — the same names come back in later rounds.
- Avoid names that describe only today's feature — the product outgrows them.
