---
name: performance-investigation
description: Fix a performance problem by measuring first, changing one thing at a time, and reporting numbers.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [edit_file, write_file, apply_patch, run_command]
---

# Performance investigation

Make code faster or leaner with evidence. Every claimed gain needs a before and an after measurement taken the same way.

## Procedure

1. Define the problem as a number: which operation, which input, which metric (latency, throughput, memory, start-up time), the current value and the target. Ask the user if the target is unknown.
2. Read the guides that exist and look for the project's own benchmarks, profiling notes and performance tests. Reuse them.
3. Build a repeatable measurement:
   - use the project's benchmark harness, or write a small one with `write_file`;
   - use realistic input sizes;
   - build in the mode users run, not a debug mode;
   - warm up, then repeat enough times to see the spread, and record the median and the spread, not one run.
4. Record the baseline with `run_command`, together with the machine, the build mode and the input.
5. Profile to find where the time or memory goes, with the platform's profiler or targeted timers. Optimize only what the profile points to.
6. Form one hypothesis per change, for example "this loop allocates on every iteration".
7. Make that one change with `edit_file` or `apply_patch`. Run the tests to confirm behaviour is unchanged.
8. Measure again the same way. Keep the change only if the gain is larger than the run-to-run spread; otherwise revert it.
9. Repeat from step 5 until the target is met or the profile shows no large remaining cost.
10. Re-read the change with `git_diff`. Report baseline and final numbers with their spread, the measurement command, the conditions, and what each kept change contributed.

## Pitfalls

- Never report a gain you did not measure — an estimate is not a result.
- Change one thing between measurements — two changes cannot be attributed.
- Compare only runs taken under the same conditions — other load, heat, caches and clock scaling all move the numbers.
- Check that the benchmark still does the real work — compilers and caches can remove or skip it.
- Do not trade correctness or readability for a gain within the noise — it costs more than it returns.
- Remove temporary harnesses and timers before finishing unless the project wants to keep them — they clutter the code.
