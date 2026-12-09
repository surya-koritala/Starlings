---
name: competitive-analysis
description: Compare competing products on facts from public primary sources, with dated citations.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file]
---

# Competitive analysis

Build a sourced picture of how competing products compare, for a stated decision, using only public information.

## Procedure

1. Ask the user with `ask_user` what decision the analysis supports (positioning, pricing, roadmap, purchase) and from whose point of view.
2. Agree the list of competitors, including indirect alternatives and the option of doing nothing. Use `web_search` to find ones the user did not name.
3. Fix the dimensions to compare: target customer, core features, pricing and packaging, integrations, deployment, support, and proof points.
4. For each competitor, read primary sources with `web_fetch`: product and pricing pages, documentation, changelogs, public filings, and job postings for direction.
5. Record each fact with its URL and the date read. Mark a cell "not public" when no source states it.
6. Add independent evidence: user reviews, community discussions and benchmark reports. Label these as third-party views and note how many reviews a pattern rests on.
7. Build a comparison table with `write_file`, one row per dimension and one column per product, using the same units across a row.
8. Summarize each competitor in a few lines: who it serves best, its strongest point, its weakest point, and its recent direction.
9. State the findings for the decision: where the user's product or option is ahead, behind or undifferentiated, with the evidence for each.
10. List what could not be verified and how the user could find out, such as a trial or a sales conversation they conduct themselves.

## Pitfalls

- Use only public, lawfully available information — misrepresenting identity or using leaked material creates legal and ethical exposure.
- Date every fact — pricing and features change and an undated table decays silently.
- Do not treat a marketing claim as a capability — check documentation or independent tests.
- Compare like with like — plans, tiers and usage levels differ and a mismatched row misleads.
- Report where the competitor is better — an analysis that flatters the reader is useless for decisions.
- Keep inference labelled as inference — guesses about strategy read as facts once they are in a table.
