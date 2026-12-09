---
name: quantization-check
description: Check a quantized model keeps acceptable quality, speed and memory versus its full-precision source.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [run_command, write_file]
---

# Quantization check

Decide whether a quantized model can replace its full-precision source by measuring quality, speed and memory side by side on the same inputs.

## Procedure

1. Ask the user with `ask_user` for the target hardware, the acceptable quality loss, and the speed or memory goal that motivates quantization.
2. Record both models exactly: source checkpoint, quantization method, bit width, group size, calibration data and tool version.
3. Check that the calibration data resembles real inputs and does not overlap the evaluation set.
4. Run the same evaluation suite on both models with `run_command`, with pinned decoding settings and seeds.
5. Compare per-task scores with confidence intervals, and also per-example agreement: the share of outputs that change.
6. Probe known weak spots for low bit widths: long contexts, arithmetic, code, rare languages and structured output.
7. Measure perplexity or log-likelihood on a held-out text sample as a quick sensitivity check.
8. Benchmark on the target hardware: load time, peak memory, latency at batch one, and throughput at the expected batch size, after warm-up.
9. Confirm the serving stack actually runs quantized kernels by checking the reported kernels or throughput, not just the file size.
10. Write a report with `write_file`: a table of quality, speed and memory for both models, the slices that lost most, and a recommendation the user decides on.

## Pitfalls

- Do not judge quality by perplexity alone — small perplexity changes can hide large task losses.
- Benchmark on the hardware that will serve — speedups do not transfer between GPU generations or CPUs.
- Compare at equal decoding settings — a changed temperature or length limit swamps the quantization effect.
- Check outlier-heavy layers — some methods need them kept at higher precision to avoid collapse.
- Keep the full-precision model available — re-quantizing with another method needs the source.
