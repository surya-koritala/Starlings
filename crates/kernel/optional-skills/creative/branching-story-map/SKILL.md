---
name: branching-story-map
description: Map an interactive or branching story with nodes, choices, state and endings.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file]
---

# Branching story map

Plan an interactive story as a map of scenes and choices that stays manageable to write and to test.

## Procedure

1. Ask with `ask_user` for the platform or engine, the length, the number of endings wanted, and the premise.
2. Choose a branching shape: branch and bottleneck (branches rejoin at key scenes), a few long branches, or a hub with side paths. Say why it fits the scope.
3. List the nodes (scenes) with an ID, a one-line summary and the choices leaving it.
4. For each choice state where it leads and any state it sets (variables, items, relationship values).
5. Make choices differ in values or strategy, not just "left or right", and show their consequences later.
6. Define the endings and the conditions that reach each one.
7. Check the map: every node is reachable, no dead ends except endings, and every state variable is both set and read.
8. Write the map with `write_file` as a node list, and optionally as a text graph format the user's tool can import.

## Pitfalls

- Branches multiply fast — without bottlenecks the writing load becomes impossible.
- Never set a variable that nothing reads — it is wasted work and a likely bug.
- Signal the stakes of a choice — blind choices feel arbitrary.
- Test every path at least once — unreachable endings are common.
