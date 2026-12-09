---
name: batch-inference-job
description: Run a large offline inference job that is resumable, checked for quality and within budget.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [create_file, run_command, write_file]
---

# Batch inference job

Score or generate outputs for a large set of inputs offline, in a way that survives interruptions, keeps costs known, and produces checked results.

## Procedure

1. Confirm with `ask_user` the input set, the model and version, the output schema, the deadline and the spending limit.
2. Estimate cost and time from a measured sample: run a hundred inputs through `run_command`, measure throughput and cost, and extrapolate. Ask the user before starting the full job if the estimate is near the limit.
3. Give every input a stable identifier and split the set into shards of fixed size.
4. Write the job with `create_file`: process one shard at a time, write outputs keyed by input identifier, and record completed shards so a restart skips them.
5. Use the provider's batch interface where it exists, since it is often cheaper, or set batch size and concurrency to fit memory and rate limits.
6. Retry transient failures with backoff and write permanent failures with their error to a separate file.
7. Validate every output against the schema as it is written; send invalid ones to the failure file.
8. Run a pilot shard end to end and read a sample of outputs by eye before running the rest.
9. During the run, track progress, error rate and spend, and pause if the error rate climbs.
10. At the end, reconcile counts: inputs equal outputs plus failures. Report the reconciliation, failure causes, total cost and output location with `write_file`.

## Pitfalls

- Never write outputs only at the end — one crash then loses the whole run.
- Pin the model version for the whole job — a mid-run change splits the outputs into two populations.
- Do not exceed the agreed spending limit — stop and ask the user first.
- Keep input order irrelevant by joining on identifiers — parallel workers finish out of order.
- Stop rented machines when the job ends — ask the user before deleting any instance or stored data.
