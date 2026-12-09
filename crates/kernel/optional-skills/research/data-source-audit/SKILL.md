---
name: data-source-audit
description: Audit a data source for provenance, coverage, quality, licence and fitness for a stated use.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [run_command, write_file]
---

# Data source audit

Decide whether a dataset or data feed can be trusted for a specific use, by checking where it comes from, what it covers, how clean it is, and what its terms allow.

## Procedure

1. Ask the user with `ask_user` for the intended use and the questions the data must answer.
2. Establish provenance from documentation with `web_fetch` and `read_file`: publisher, collection method, update frequency, revisions policy, and who funds it.
3. Read the licence or terms of use and note what they allow: commercial use, redistribution, derived works, attribution.
4. Profile the data with a script through `run_command`: rows, fields, types, time coverage, geographic or group coverage, missing values and duplicates.
5. Check definitions: what each field means, its unit, and whether definitions changed over time.
6. Cross-check a sample of values against an independent source and record agreement.
7. Look for known issues: errata pages, revisions, discussions of problems, and breaks in series.
8. Assess bias: who or what is under- or over-represented, and how that affects the intended use.
9. Write the audit with `write_file`: a verdict of fit, fit with caveats, or not fit, with evidence per criterion and the checks to repeat on each update.

## Pitfalls

- Do not trust a field's name — read its definition, since similar names often mean different things.
- Treat a missing licence as "not permitted" until clarified — the user carries the legal risk.
- Watch for silent revisions — published history can change after the fact.
- Never infer completeness from size — large data can still miss whole groups.
- Use of data about people may be subject to law — the decision belongs to the user and a qualified professional.
