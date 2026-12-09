---
name: accessibility-audit
description: Audit a web page or component for accessibility barriers against WCAG and report fixes by severity.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [run_command, write_file]
---

# Accessibility audit

Find the barriers that stop people using a page with a keyboard, a screen reader, magnification or reduced vision, and report each with a concrete fix.

## Procedure

1. Fix the scope with the user: which pages, components or flows, and which conformance target (commonly level AA of the current Web Content Accessibility Guidelines). Read the project's guides (AGENTS.md, CONTRIBUTING.md) for a stated target or component library.
2. Get the markup that users really receive. Read the templates and components with `read_file` and `grep`, and for a running page capture the rendered document with an installed headless browser through `run_command`; `web_fetch` alone misses script-rendered content.
3. Run an automated checker over the rendered page when one is installed or the project already depends on one. Record its findings, knowing that automated tools detect only a minority of barriers.
4. Check the structure by reading the markup:
   - one main heading, and heading levels that descend without skipping;
   - landmark regions for header, navigation, main content and footer;
   - the page language declared, and a descriptive page title;
   - lists, tables and buttons built from their native elements.
5. Check names and alternatives: every image has an alternative text that conveys its purpose or is marked decorative; every form control has a programmatically associated label; every icon-only button and link has an accessible name; link text makes sense out of context.
6. Check keyboard operation from the code: every interactive element is a focusable native control or has the full keyboard behaviour of its role; the focus order follows the visual order; focus is visible; dialogs move focus in, keep it inside and return it on close; nothing depends on hover alone.
7. Check colour and presentation: compute the contrast ratio of text and of interface components against their backgrounds from the style values and compare with the target's thresholds; confirm that information is not conveyed by colour alone and that the layout survives large zoom and narrow widths.
8. Check dynamic behaviour: status messages and validation errors are announced through a live region or by moving focus, errors name the field and the remedy, and motion respects the reduced-motion preference.
9. Check the use of ARIA attributes: roles match the behaviour, required states are present and updated, and no native element has been given a role that removes its meaning.
10. Write the report with `write_file` when the user wants a file. Each finding carries the location, the guideline criterion it fails, who it blocks, the severity and the corrected markup. Order by severity: blockers of a whole task first.
11. State what was not verified. Code reading and automated tools do not replace testing with real assistive technology and real users; list the manual checks that remain.

## Pitfalls

- Do not report a clean automated scan as "accessible" — tools miss most barriers, including wrong reading order and meaningless alternative text.
- Do not add ARIA where a native element exists — a real button brings keyboard and screen-reader behaviour that a labelled generic element lacks.
- Do not remove focus outlines without an equally visible replacement — keyboard users lose their place.
- Do not write alternative text that repeats "image of" or the file name — describe the purpose, or mark the image decorative.
- Do not judge contrast by eye — compute the ratio from the actual foreground and background values.
- Do not hide content from assistive technology to silence a checker — the barrier remains and is now invisible to the audit.
