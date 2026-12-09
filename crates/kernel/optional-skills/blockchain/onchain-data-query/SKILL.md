---
name: onchain-data-query
description: Answer a question from public blockchain data with reproducible queries and checked numbers.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [create_file, run_command, write_file]
---

# On-chain data query

Answer a question such as balances, flows, holders or activity from public blockchain data, with queries anyone can re-run and numbers checked against a second source.

## Procedure

1. Ask the user with `ask_user` for the question, the network, the addresses or contracts involved, and the block or time range.
2. Pin the range by block numbers, not only times, so results are reproducible.
3. Choose a source: a node's RPC interface, a public indexer, or a query platform with decoded tables; note its freshness and limits.
4. Get contract interfaces and token decimals from verified sources, and confirm contract addresses from official publications.
5. Write the query or script with `create_file`, decoding events such as transfers, and run it with `run_command`.
6. Handle units: convert raw integers with the token's decimals, and state whether amounts are in tokens or a currency at a stated price source and time.
7. Check results: compare totals with a block explorer for a sample, and reconcile known balances.
8. Watch for complications: internal transfers, contract upgrades and proxies, wrapped assets, and reorganised recent blocks.
9. Write the answer with `write_file`: the number, the query, the block range, the source, and the checks done.

## Pitfalls

- Do not equate an address with a person — linking addresses to people is uncertain and can harm privacy.
- Exclude the latest blocks or wait for finality — recent data can change.
- Rate limits and pagination silently truncate results — check the count of returned rows.
- This is data, not investment advice — financial decisions belong to the user and a qualified professional.
- Never use or request private keys — reading public data does not need them.
