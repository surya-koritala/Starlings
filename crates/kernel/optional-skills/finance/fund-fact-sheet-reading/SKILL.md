---
name: fund-fact-sheet-reading
description: Explain a fund fact sheet or key information document in plain words. Not financial advice.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file]
---

# Read a fund fact sheet

Explain what an investment fund's fact sheet or key information document says, in plain words, so the user understands it before speaking to an adviser.

## Procedure

1. Ask the user with `ask_user` for the document (file or official link) and what they want to understand. Read it with `read_file` or `web_fetch`.
2. Record the basics with their page: fund name, identifier, provider, objective, the type of assets, region, benchmark, and the date of the data.
3. Explain the costs: ongoing charges, entry and exit charges, transaction costs, and any performance fee, and show what they mean on an example amount the user chooses.
4. Explain the risk: the stated risk indicator and what the scale means, the main risks the document lists, and currency exposure.
5. Explain past performance against the benchmark over the periods shown, noting that past performance does not predict future returns.
6. List the top holdings and sector or country weights, and say how concentrated the fund is.
7. List terms the user may not know with a one-line definition each.
8. Write the explanation with `write_file`, citing the page for every figure, and list questions the user could ask an adviser.

## Pitfalls

- Explain, never recommend — whether to buy, hold or sell belongs to the user and a qualified financial adviser.
- Use only figures from the document or official provider pages, with their dates — fact sheets go stale quickly.
- Do not compare funds on past returns alone — costs and risk matter as much.
- Never place a trade or open an account — that needs the user's own action and explicit approval.
