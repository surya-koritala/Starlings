---
name: literature-review
description: Survey the published work on a question with a documented search and a themed synthesis.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file]
---

# Literature review

Produce a review of what is known on a question, with a search someone else could repeat and a synthesis organized by theme.

## Procedure

1. Fix the question, the scope (field, years, publication types) and the purpose of the review with `ask_user` when they are not stated.
2. Write the inclusion and exclusion rules before searching, such as peer-reviewed or preprint, language, and study type.
3. Build search strings from the key concepts and their synonyms. Record each query and where it was run.
4. Search with `web_search` across scholarly indexes, preprint servers and the publication pages of the main venues and groups in the field.
5. Screen by title and abstract against the rules, and keep a count of found, excluded and kept with the reason for exclusions.
6. Read each kept paper with `web_fetch`, at least the abstract, methods, results and limitations. Mark any paper where only the abstract was accessible.
7. Follow references backward and citations forward from the key papers to find work the search missed.
8. Extract into a table written with `write_file`: citation, question, method, data, main result with numbers, limitations, and a link.
9. Group the papers by theme or approach. For each theme, say what is agreed, what is contested and what evidence each side has.
10. Identify gaps: questions nobody has tested, methods not yet applied, and results that have not been replicated.
11. Write the review: scope and search method, themes, gaps, and a reference list with a working link for every entry.

## Pitfalls

- Never cite a paper you have not opened — titles and abstracts misstate results often enough to matter.
- Never invent a reference, author or year — verify each entry against the fetched page.
- Do not weigh all papers equally — sample size, method and replication decide how much a result counts.
- Distinguish preprints from reviewed work — an unreviewed result may change or be withdrawn.
- Report contradicting findings — a review that shows only one side is advocacy.
- Summarize in your own words and quote sparingly — long copied passages breach copyright and add nothing.
