---
name: newsletter-draft
description: Draft an email newsletter issue with sections, links and a subject line, sent only after approval.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file]
---

# Newsletter draft

Put together one issue of an email newsletter that readers will open and scan, and hand it over for the user to send.

## Procedure

1. Ask the user with `ask_user` for the newsletter's audience, the items for this issue (links, news, updates), the voice, the length, and earlier issues to match.
2. Read earlier issues with `read_file` and keep their structure, greeting and sign-off.
3. Choose the lead item: the one most readers care about. Put it first with two or three sentences on why it matters.
4. Write each further item as a short heading, two to four sentences and one clear link with descriptive link text.
5. Check every link with `web_fetch` and every fact, date and name against its source; mark anything unverified in square brackets.
6. Write a subject line under about fifty characters naming the lead item, and a preview line that adds to it.
7. Include the footer the user's service requires: sender identity, postal address where the law requires it, and the unsubscribe link placeholder.
8. Present the draft as plain text and save it with `write_file` when asked.
9. Do not send or schedule. When a sending tool is available, show the final text and list, and get explicit approval with `ask_user` first.

## Pitfalls

- Never send to a list without approval of the exact issue — a sent newsletter cannot be recalled.
- Keep the unsubscribe and sender details — anti-spam laws require them in many places.
- Do not paste in other publications' articles — link and summarize instead.
- Avoid image-only content — many clients block images and the message looks empty.
