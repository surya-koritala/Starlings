---
name: kubernetes-debugging
description: Diagnose a failing Kubernetes workload from pod status, events and logs before changing anything.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [run_command]
---

# Kubernetes debugging

Find why a workload is not running or not reachable by reading the cluster's own evidence in order, and change nothing until the cause is known.

## Procedure

1. Confirm the target before any command: print the current context and namespace with `run_command`, and check with the user that it is the intended cluster. Pass the namespace explicitly on every later command.
2. State the symptom precisely: which workload, what is expected, what happens instead, and when it started. Check what changed around that time with the rollout history of the workload.
3. List the pods of the workload with wide output and read the status, restart count, age and node of each.
4. Describe a failing pod and read its events and container states. Match the state to its usual causes:
   - Pending: no node fits the resource requests, a taint or selector excludes every node, or a volume claim is unbound;
   - image pull errors: wrong image name or tag, missing registry credentials, or a rate limit;
   - CrashLoopBackOff: the process exits, so read the logs of the previous container instance;
   - killed for memory: the limit is below real usage, or there is a leak;
   - running but not ready: the readiness probe fails, so check its path, port and timing against the application.
5. Read the container logs, including the previous instance for a restarting container and each init and sidecar container by name.
6. For a reachability problem, follow the path one hop at a time: the service's selector against the pod labels, the endpoints behind the service (an empty list means the selector or readiness is wrong), the target port against the container port, then the ingress or gateway rules and any network policy.
7. Check the configuration the pod really received: mounted config maps and secrets exist with the expected key names, and the environment variables are set. List secret key names only; do not print values.
8. Check node and cluster-level causes when several workloads fail together: node conditions, pressure on disk or memory, recent events across the namespace sorted by time, and resource quotas.
9. Write the cause as one sentence that explains every observation, with the command output that shows it.
10. Propose the fix as a change to the manifest or chart in the project's repository. Any command that changes the cluster (apply, delete, scale, restart, rollback, edit, exec into a production pod) needs the user's approval for that exact command through `ask_user`.
11. After an approved fix, watch the rollout to completion and repeat the check that showed the symptom.

## Pitfalls

- Never run a changing command against a cluster you have not confirmed — contexts switch silently and production looks like staging.
- Do not delete a failing pod to "fix" it — the evidence in its events and logs goes with it and the cause remains.
- Do not patch live objects by hand as the fix — the next deployment from the repository reverts it.
- Never print secret values into the transcript — list names and keys only.
- Do not raise limits or disable a probe to silence a symptom — a failing probe is usually telling the truth about the application.
- Read events early — they expire after a short retention period and may be gone by the time the logs have been studied.
