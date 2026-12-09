---
name: game-balance-review
description: Review game balance from rules, numbers and play data, and propose small, testable changes.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [run_command, write_file, create_file]
---

# Game balance review

Find which options in a game are too strong or too weak, using its numbers and real play data, and propose changes small enough to test one at a time.

## Procedure

1. Ask the user with `ask_user` for the game, its type (competitive, cooperative, single-player), the design intent, and what players complain about.
2. Gather the numbers with `read_file`: unit or card stats, costs, damage, rates and rewards, from data files or rule text.
3. Gather play data if it exists: pick rates, win rates per option, match length, and resource curves over time.
4. Compute simple value measures with a script made with `create_file` and run with `run_command`: value per cost, damage per time, expected outcome per choice.
5. Flag outliers: options with both high pick and high win rates, options almost never picked, and dominant strategies that leave other choices pointless.
6. Separate real imbalance from skill effects by checking results at different player skill levels.
7. Check interactions: combinations that are much stronger than their parts.
8. Propose changes as small numeric adjustments, one per outlier, each with the expected effect and the metric that will confirm it.
9. Write the review with `write_file`: findings, evidence, proposed changes, and a playtest plan.

## Pitfalls

- Do not change many numbers at once — the effect of each becomes unknowable.
- Low win rate can mean hard to play, not weak — check results by skill level.
- Keep the design intent — balance toward the intended experience, not toward equal numbers everywhere.
- Small samples mislead — state the number of games behind each rate.
