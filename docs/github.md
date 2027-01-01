# Memhush delivery on GitHub

Use [Issues](https://github.com/Nitsh-kumar/memhush/issues) for work and evidence, [milestones](https://github.com/Nitsh-kumar/memhush/milestones) for release scope, and [pull requests](https://github.com/Nitsh-kumar/memhush/pulls) for review. Public discussion must use synthetic data. Keep personal paths, private memories, credentials and sensitive security reports out of issues, commits and Actions output.

For suspected vulnerabilities, follow the [private reporting instructions](../SECURITY.md).

## Merging into main

Open a pull request from a short-lived branch. Bring it up to date with `main`, resolve review conversations and wait for both `verify (macos-latest)` and `verify (ubuntu-latest)` to pass. Use squash merge. GitHub blocks direct pushes, force pushes and deletion of `main`.

While there is one maintainer, GitHub requires zero approving votes. Record the independent review and verification evidence in the pull request before merging.

## From request to release

1. File a work request or reproducible bug. During triage, link duplicates and assign a requirement ID, priority, milestone and acceptance examples. Use needs-info if an answer is missing.
2. Mark planning work backlog. Mark an independent task ready-for-agent only with a bounded path and explicit checks. Use ready-for-human for decisions. Keep dependencies visible as issue links and mark blocked work.
3. One coordinator assigns an owner and moves the issue to in-progress. Use one branch and worktree per writer. Parallelize only disjoint paths. Keep shared manifest, lockfile, protocol and workflow changes with the coordinator.
4. Link a pull request and move the issue to in-review. Record the tested revision and relevant commands. A reviewer should reproduce both the desired behavior and the denied or failing path. A passing fixture validator alone cannot prove recall accuracy.
5. Recheck the integrated result. Close the issue with evidence only once its acceptance checks pass. Keep cross-milestone regression work linked. Reopen on regression.

Use one current workflow label per open issue. Area and priority labels remain independent. Weekly, review [blocked work](https://github.com/Nitsh-kumar/memhush/issues?q=is%3Aopen+label%3Ablocked), [ready tasks](https://github.com/Nitsh-kumar/memhush/issues?q=is%3Aopen+label%3Aready-for-agent) and [review requests](https://github.com/Nitsh-kumar/memhush/issues?q=is%3Aopen+label%3Ain-review). Check the milestone demo before moving to the next stage. The founder approves release after the week-long trial and privacy checks.

## V1 milestone demos

| Milestone | Exit demonstration |
| --- | --- |
| M1 · Private foundation | Restart encrypted storage, reject wrong keys, enforce project boundaries, exercise retries and freeze retrieval fixtures. |
| M2 · Local alpha | Save, find, correct, pin, forget and purge facts using the CLI. |
| M3 · Integration beta | Retrieve by paraphrase offline, revoke agent access mid-session and reconnect a second client. |
| M4 · Release candidate | Install on a clean account, exercise failures and complete the seven-day trial on a fixed candidate. |

M2 is the first usable local product. No delivery dates are committed. Real prompt capture and key recovery are outside the v1 baseline.
