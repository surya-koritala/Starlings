---
name: threat-model
description: Build a threat model of a system from its data flows, trust boundaries, threats and mitigations.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file]
---

# Threat model

Work out what can go wrong with a system by following its data across trust boundaries, and decide what to do about each threat.

## Procedure

1. Fix the scope with the user through `ask_user`: the system or feature, the assets that matter (data, money, availability, reputation), the attackers that are realistic, and what is explicitly out of scope.
2. Learn the system from its own material: design documents, deployment and infrastructure definitions, route tables, authentication code and the project's guides (AGENTS.md, a security policy file). Use `glob`, `grep` and `read_file`; do not model from the description alone.
3. List the elements: external actors, processes and services, data stores, and third-party dependencies. For each data store, name the most sensitive data it holds.
4. List the data flows between elements, each with its protocol, the authentication on it, whether it is encrypted, and the data it carries.
5. Draw the trust boundaries: every place where data passes between different levels of privilege or control. Typical ones are the internet to the edge, the edge to internal services, a service to its database, one tenant to another, the user's device to the server, and the build pipeline to production.
6. Enumerate threats per boundary crossing with a fixed checklist, so that none is skipped:
   - spoofing of an identity;
   - tampering with data in transit or at rest;
   - repudiation of an action for lack of a trustworthy record;
   - disclosure of information;
   - denial of service;
   - elevation of privilege.
7. Add the threats that checklists miss: abuse of legitimate features, a compromised dependency or build step, a malicious or mistaken insider, a lost device or leaked credential, and failure of a third party.
8. For each threat, record the existing control and verify it in the code or configuration with `grep` and `read_file`. A control that is described but cannot be found counts as absent.
9. Rate each remaining threat by likelihood and impact on a simple three-level scale, with one line of reasoning for each rating.
10. Decide a response for each: mitigate with a specific change, accept with a named owner and reason, transfer, or remove the feature. Ask the user for the decisions that are theirs to make.
11. Write the model with `write_file` where the user wants it: scope and assumptions, the diagram as a text list of elements, flows and boundaries, the threat table, the decisions, and the open questions. State the date of the design it reflects, and which changes should trigger a revision.

## Pitfalls

- Do not model only the outside attacker — insiders, dependencies and the build pipeline cross trust boundaries too.
- Do not list a control you have not located in the code or configuration — assumed controls are where real breaches happen.
- Do not produce a hundred unranked threats — an unprioritised list is not acted on.
- Do not confuse encryption with authorisation — an encrypted channel still delivers data to whoever is allowed to ask.
- Do not attack the live system to "confirm" a threat — a threat model is analysis, and testing needs separate written authorisation.
- Do not file the model and forget it — it describes one design and goes stale with the next architectural change.
- Keep exploitable detail about unfixed weaknesses in a restricted location — the document is a map for an attacker as well.
