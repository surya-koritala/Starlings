---
name: inference-cost-estimate
description: Estimate the cost of serving a model from measured throughput, traffic and price inputs.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [run_command, write_file]
---

# Inference cost estimate

Estimate what a model will cost to serve, built from measured numbers and stated assumptions so the user can see what drives the total. The spending decision belongs to the user.

## Procedure

1. Ask the user with `ask_user` for expected traffic: requests per day, peak-to-average ratio, average input and output size, and latency target.
2. List the options: hosted API priced per token or request, rented GPU instances, reserved capacity, or own hardware.
3. For hosted APIs, fetch current published prices with `web_fetch` and note the date read on the page and any separate input, output, cached and batch rates.
4. For self-hosting, measure throughput on the intended hardware with `run_command`: tokens or requests per second at the latency target and realistic batch sizes.
5. Compute the instances needed at peak, not average, plus a headroom margin, and multiply by hourly price and hours per month.
6. Add overheads: idle capacity, storage, network egress, monitoring, retries, and engineering time if the user wants it counted.
7. Show cost per thousand requests and per month for each option, with the formula and every input in a table written by `write_file`.
8. Run a sensitivity check: how the total changes if traffic doubles, outputs are twice as long, or utilisation falls.
9. Mark each input as measured, quoted from a source, or assumed.

## Pitfalls

- Do not use vendor peak throughput figures — they are measured at batch sizes and lengths that rarely match real traffic.
- Size for peak load — average-based sizing breaks the latency target at busy hours.
- Prices change often — quote the source and the date it was read, and recheck before a commitment.
- Never commit to reserved capacity or any purchase for the user — ask with `ask_user` and leave the decision to them.
- Count failed and retried calls — they are billed too.
