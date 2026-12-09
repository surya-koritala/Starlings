---
name: secret-leak-response
description: Respond to a leaked credential by revoking it first, then scoping exposure and preventing repeats.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [run_command, edit_file, write_file]
---

# Secret leak response

Handle a credential that has been exposed in a repository, log, message or artifact, in the order that limits the damage: revoke, scope, clean, prevent.

## Procedure

1. Establish the facts without spreading the secret: what kind of credential it is, where it appeared, since when, and who could see that place. Refer to it by its type and last four characters only; never repeat the full value in the transcript, a commit message or a ticket.
2. Tell the user at once that the credential must be treated as compromised from the moment of exposure, whatever is done to remove it afterwards. Ask with `ask_user` who owns the credential and who may revoke it.
3. Revoke or rotate first. The owner issues a replacement, deploys it to the systems that use the credential, and revokes the old one. Do this yourself only when the user asks and approves the exact command through `ask_user`; revocation can break running systems, so list what depends on the credential beforehand.
4. Confirm the revocation: the old value is rejected by the service, checked by the owner or by a harmless authenticated read that the user approves.
5. Scope the exposure in the repository with `run_command`: search the full history of all branches and tags for the value and for others like it, and find the first commit that contains it. Check whether that commit was pushed, and to which remotes, forks and mirrors.
6. Scope it elsewhere: pipeline logs and artifacts, container image layers, published packages, issue and review comments, chat exports, backups and local caches.
7. Ask the owner to review the credential's usage logs from the first exposure onward for access they do not recognise. Unrecognised use turns this into a security incident for the user's incident process, beyond this procedure.
8. Remove the secret from the current tree with `edit_file`: replace it with a read from the environment or the project's secret store, and add an example configuration file that has no real values.
9. Decide on a history rewrite with the user. It needs a forced update of shared branches, every contributor to re-clone, and a request to the hosting provider to purge cached copies, and it still cannot recall copies already taken. Perform it only on explicit approval.
10. Prevent a repeat: add the file pattern to the ignore file, enable a secret scanner as a pre-commit hook and in the pipeline, following the project's guides (AGENTS.md, CONTRIBUTING.md), and run it once over the whole history to find any other secrets.
11. Write a short record with `write_file`: the credential type, exposure window, locations, time of revocation, findings from the usage review, and the prevention added. The record contains no secret values.

## Pitfalls

- Never treat deleting the file or the commit as the fix — the secret is already copied, and only revocation ends its usefulness.
- Do not test whether a leaked credential still works by using it without the owner's approval — that use may itself be unauthorised access.
- Never paste the secret into search engines, online tools or chat to "check" it — each is a new exposure.
- Do not rewrite shared history without agreement — it breaks every clone and hides the evidence of when the leak began.
- Do not rotate only the leaked key and stop — credentials stored beside it in the same file or commit are exposed as well.
- Do not put the secret's value in the incident record, a commit message or a ticket — those are widely readable.
- Do not assume a private repository made the leak harmless — everyone with read access, every integration and every clone has the value.
