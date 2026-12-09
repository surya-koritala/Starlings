---
name: api-design-review
description: Review an HTTP or library API design for consistency, compatibility, errors and misuse resistance.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: []
---

# API design review

Review a proposed or changed API against the project's own conventions and against the ways callers will really use and misuse it.

## Procedure

1. Find the definition under review: the schema file, route table, interface or header. Use `glob` and `grep` to locate it and `git_diff` to see exactly what changed.
2. Read the project's API guidelines if any exist (AGENTS.md, CONTRIBUTING.md, a style guide or design-notes directory). Then read two or three existing endpoints or modules as the reference for naming and shape.
3. List every caller-visible element: operations, parameters, types, defaults, error values, status codes, headers, limits.
4. Check consistency with the existing surface: naming and casing, plural and singular forms, identifier formats, timestamp and money formats, pagination style, and how optional and absent values are expressed.
5. Check compatibility for a change to an existing API. Flag each of these as breaking:
   - a removed or renamed field, operation or enum value;
   - a new required input, or a tightened validation rule;
   - a changed type, default, unit or meaning;
   - a changed error code or status for the same condition.
6. Check failure behaviour: every operation states its errors, errors carry a stable machine-readable code and a human message, and validation failures name the offending field.
7. Check repeat and concurrent use: which operations are safe to retry, whether create operations accept an idempotency key, and how concurrent updates are detected.
8. Check limits and growth: lists are paginated with a bounded page size, large payloads have a stated limit, and long work returns a handle rather than holding the request open.
9. Check access: each operation states who may call it, identifiers cannot be guessed to reach another party's data, and responses omit fields the caller should not see.
10. Write a small example of the commonest call and the commonest mistake. An API that makes the mistake easier than the correct call needs redesign.
11. Report findings ordered by severity, each with the element, the problem, the caller it hurts and a concrete alternative. Separate breaking issues from preferences.

## Pitfalls

- Do not apply an outside style guide over the project's established one — consistency within one API matters more than any single rule.
- Do not approve a breaking change because no caller is known — published interfaces have callers nobody listed.
- Do not review only the success path — callers spend most of their code on errors, limits and retries.
- Avoid boolean parameters that select behaviour — they cannot grow a third option and read poorly at call sites.
- Do not accept fields "for future use" — unused surface still has to be supported once shipped.
- Keep the review to the design — rewriting the implementation is a separate task the author did not ask for.
