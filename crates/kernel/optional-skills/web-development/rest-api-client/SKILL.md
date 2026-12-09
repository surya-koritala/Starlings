---
name: rest-api-client
description: Build a client for an HTTP API with timeouts, retries, pagination, typed errors and mocked tests.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file, run_command]
---

# REST API client

Write a client for an HTTP API that behaves well when the network and the server do not, and that can be tested without calling the real service.

## Procedure

1. Read the API's official documentation with `web_fetch`, or its machine-readable description when one is published. Note the base address, the authentication scheme, the versioning, the rate limits, the pagination style, the error format and any idempotency mechanism.
2. Read the project's guides (AGENTS.md, CONTRIBUTING.md) and search with `grep` for an existing HTTP library and existing clients. Use the same library and layout; do not add a second one.
3. Ask the user with `ask_user` which operations are needed, and implement those rather than the whole API.
4. Create the client module with `write_file`. One object holds the base address, the credentials and a reused connection pool; each operation is a method with typed inputs and a typed result.
5. Take credentials from the environment or the project's secret store at construction time, send them only in headers, and attach them only to requests for the API's own host.
6. Set explicit timeouts on every request: a short one for connecting and a longer one for the response. A default of no timeout hangs the caller indefinitely.
7. Implement retries with care:
   - retry only connection failures, timeouts, rate-limit responses and server-side errors;
   - retry only idempotent requests, or writes that carry an idempotency key;
   - back off exponentially with random jitter, honour the server's retry-after header, and cap the attempts and the total time.
8. Map failures to distinct error types the caller can handle: authentication, permission, not found, validation with field details, rate limited, server error, network error. Include the status, the request identifier and the server's error code.
9. Implement pagination as an iterator that fetches further pages on demand and follows the server's cursor or next link exactly.
10. Validate response bodies against the expected shape at the boundary, tolerate unknown extra fields, and fail clearly when a required field is missing.
11. Write tests against a mocked transport or a local stub server: success, each error type, a retry that later succeeds, retries exhausted, a timeout, and multi-page listing. Run them with `run_command`. A check against the real service, above all any call that writes, pays or sends, needs the user's approval through `ask_user` and should use a sandbox account when the provider offers one.

## Pitfalls

- Never write a credential into source, tests, fixtures or logs — redact the authorisation header wherever requests are logged.
- Do not retry a non-idempotent write blindly — a timeout does not mean it failed, and a repeat can charge or create twice.
- Do not retry without a cap and backoff — a fleet of clients retrying at once keeps a recovering service down.
- Do not treat every non-success status alike — a validation error must not be retried, and a rate limit must not be reported as a failure.
- Do not build query strings or paths by joining text — use the library's encoding, or special characters corrupt the request.
- Do not disable certificate verification to get past an error — it removes the protection the connection exists to provide.
- Do not record real responses containing personal data as test fixtures — construct synthetic ones.
