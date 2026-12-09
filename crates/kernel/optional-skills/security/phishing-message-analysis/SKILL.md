---
name: phishing-message-analysis
description: Analyse a suspicious email or message for phishing safely, and recommend a response.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file]
---

# Phishing message analysis

Decide whether a suspicious message is phishing without triggering it, and tell the user what to do next.

## Procedure

1. Ask the user with `ask_user` to share the message as raw source or headers if possible, and whether they clicked a link, opened an attachment or entered any details.
2. If they entered a password or payment detail, tell them first to change that password from a known-good device and contact the provider or their bank.
3. Read headers: the real sender domain, the reply-to, and the authentication results for the sender policy, signature and domain alignment.
4. Compare the sender domain with the claimed organisation's real domain, watching for look-alike characters and extra words.
5. List each link's real target without opening it; check domains against reputation services with `web_search` and never fetch the link itself.
6. Note attachments by name and type only; do not open them. Flag macro-enabled documents, archives and disguised executables.
7. Look at the content for pressure tactics: urgency, threats, unexpected invoices, requests for credentials, payment changes or gift cards.
8. Give a verdict of phishing, suspicious or likely legitimate, with the evidence.
9. Write the recommended response with `write_file`: report to the security team or provider, block the sender, and confirm any request through a known contact channel.

## Pitfalls

- Never open links or attachments from the message — even a preview can trigger tracking or exploits.
- Do not reply to the sender — it confirms the address is active.
- A passing authentication check proves the domain, not honesty — attackers own domains too.
- Confirm payment change requests by phone using a known number — not one in the message.
