---
name: git-bisect-regression
description: Find the commit that introduced a regression with git bisect and a reliable pass or fail test.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file, run_command]
---

# Git bisect a regression

Locate the exact commit that broke a behaviour by binary search over history, using a test that gives the same answer every time.

## Procedure

1. Confirm it is a regression: the behaviour worked at some earlier commit, tag or release. Get that reference from the user, the changelog or release tags, and verify it by checking it out and testing it.
2. Check the working tree with `git_status`. It must be clean. When it is not, ask the user with `ask_user` whether to stash or commit their changes; do not discard anything.
3. Record the current branch name, so the starting point can be restored at the end.
4. Write a test script with `write_file` outside the repository's tracked files (a scratch directory), so that checking out old commits does not change or remove it. It must:
   - build or install what the test needs, exiting with 125 when the commit cannot be built, which tells bisect to skip it;
   - run the single smallest reproduction;
   - exit 0 when the behaviour is correct and 1 when it is broken.
5. Prove the script on both ends with `run_command`: it must exit 1 on the bad commit and 0 on the known good commit. Run it three times on each when the failure may be intermittent.
6. Start the search with `run_command`: `git bisect start`, mark the bad and good commits, then `git bisect run` with the script. Limit the search to a path when only one area can be responsible.
7. Read the result: the first bad commit, its message and its diff. Read the bisect log to see how many commits were skipped; a result inside a skipped range is a range, not one commit.
8. Confirm the finding directly: check out the first bad commit's parent and run the script (must pass), then the first bad commit (must fail).
9. End the search with `git bisect reset`, confirm with `git_status` that the original branch is checked out, and restore anything stashed in step 2.
10. Report the commit, the specific lines in its diff that cause the fault, and the evidence from step 8. Fixing the fault is a separate task; do not revert the commit without the user's agreement.

## Pitfalls

- Never bisect with a test that sometimes passes on a bad commit — one wrong answer sends the search to the wrong half for good.
- Do not keep the test script inside the tracked tree — a checkout of an older commit can alter or delete it mid-search.
- Do not forget build state between steps — stale build output or dependencies from another commit give false results, so rebuild in the script.
- Do not mark a commit that fails to build as bad — skip it, or the search blames an unrelated breakage.
- Always finish with a reset — leaving the repository mid-bisect on a detached commit confuses every later command.
- Remember that a merge commit named as the culprit can mean the fault arises only from combining two sides — inspect both parents.
