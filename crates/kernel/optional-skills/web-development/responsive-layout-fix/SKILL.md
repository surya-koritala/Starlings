---
name: responsive-layout-fix
description: Find and fix layout breaks across screen sizes in a web page, tested at real breakpoints.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [edit_file, run_command]
---

# Responsive layout fix

Make a web page work at every screen width by finding where it breaks and fixing the layout rules, not by adding special cases.

## Procedure

1. Ask the user with `ask_user` for the page, the devices that matter, and any design reference.
2. Read the page's styles and markup with `read_file` and `grep`, and note the layout method used (flex, grid, floats) and existing breakpoints.
3. Check the viewport meta tag is present and correct.
4. Run the page locally through `run_command` and view it at a range of widths, from small phones to wide desktops, using browser automation or screenshots, and note each break: overflow, overlap, tiny text, cramped tap targets.
5. Find horizontal overflow by locating the elements wider than the viewport, usually fixed widths, long words, wide images or tables.
6. Fix with flexible rules first using `edit_file`: relative widths, max-width on media, wrapping, min and max functions, and grid or flex that reflow.
7. Add a breakpoint only where the content itself breaks, not at device sizes.
8. Make tables and code blocks scroll inside their own container when they cannot shrink.
9. Recheck all widths after each change, plus zoom at large text sizes and landscape orientation.
10. Check that keyboard focus order and reading order still follow the visual order.

## Pitfalls

- Do not hide content on small screens to fix layout — users lose information.
- Avoid fixed heights on text containers — text wraps and overflows at other widths.
- Test with long real content — short placeholder text hides breaks.
- Do not disable zoom — it breaks accessibility.
