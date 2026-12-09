---
name: gpu-job-triage
description: Diagnose a GPU job that crashes, runs out of memory, hangs or runs far slower than expected.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [run_command, write_file]
---

# GPU job triage

Find why a GPU workload fails or underperforms, using the job's logs and the device's own reports before changing any code.

## Procedure

1. Collect the facts: the exact command, the error text, the last log lines, the GPU model and count, driver and runtime versions, and the framework version. Read logs with `read_file`.
2. Query the device state with `run_command` using the vendor's management tool: memory use, utilisation, temperature, clocks, and other processes on the same GPU.
3. Classify the failure: out of memory, illegal memory access or device assertion, hang or deadlock, numerical error, or slowness.
4. For out of memory, record peak memory per step, then try in order: smaller batch with gradient accumulation, mixed precision, activation checkpointing, and freeing cached tensors between phases.
5. For device-side errors, rerun with synchronous kernel launches enabled so the stack trace points at the real operation, and check index ranges in the failing operation.
6. For hangs in multi-GPU jobs, enable the collective library's debug logging, check every rank reaches the same collective, and check network interfaces and timeouts.
7. For slowness, measure where time goes with the framework profiler: data loading, host-to-device copies, kernel time, and synchronisation. Watch GPU utilisation during a run.
8. Reproduce on the smallest configuration that still fails, and change one thing at a time.
9. Check for version mismatch between driver, runtime and framework builds, which causes many load-time failures.
10. Write the finding with `write_file`: cause, evidence, fix and the measurement after the fix.

## Pitfalls

- Do not raise memory limits or kill other processes on a shared GPU without asking the user — they may belong to someone else.
- Asynchronous launches report errors late — the line in the trace is often not the failing kernel.
- Low utilisation usually means a starved input pipeline — faster kernels will not help.
- Stop paid GPU instances that sit idle while diagnosing — ask the user with `ask_user` before stopping or deleting any instance.
- Record versions in the report — the same code can behave differently on another driver.
