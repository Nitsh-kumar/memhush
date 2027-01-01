# Memhush requirements and backlog

[Roadmap and review process](roadmap.md) · [Architecture](architecture.md)

**Baseline.** The founder confirmed encryption at rest in v1 and user control over agent integration. The remaining scope and thresholds are working proposals. A ready item is specified enough to begin. This register records acceptance criteria and initial readiness. [GitHub Issues](https://github.com/Nitsh-kumar/memhush/issues) tracks live progress.

## Decision log

| ID | State | Decision or next action |
| --- | --- | --- |
| D1 | Confirmed | Users decide how to connect agents, including cloud-backed hosts. Default-off grants by host, project and operation are the proposed implementation |
| D2 | Confirmed | Encrypt stored memories from v1. This supersedes the original v1.1 deferral |
| D3 | Approved for implementation | Use SQLCipher, macOS Keychain and one FULL-sync SQLite WAL. No plaintext fallback |
| D4 | V1 baseline | Defer CAP-01 and all raw capture. Future proposals must justify the benefit and define inspection, deletion, consent and retention |
| D5 | V1 baseline | No key recovery. Warn before initialization. Verify unrecoverable loss on disposable data before beta. Reconsider if recovery is a launch requirement |

### D3 decision record · 2027-01-01

The founder approved D3 for M1 after independent review of the synthetic restart, FTS5, WAL and wrong-key checks. A single transactional journal avoids coordinating replay and deletion across two logs. A second application journal was considered and deferred. Revisit if independent rebuild becomes a requirement or supported builds cannot preserve encryption and durability. This affects SEC-01, SCOPE-01, RUN-01, LOCK-01, FACT-01, LIFE-01 and FIND-01. Approval does not waive Keychain, migration, isolation, failure or platform tests.

## V1 register

P0 blocks release. P1 is planned and may be deferred by a recorded scope decision. Engineering owns delivery and evidence unless otherwise stated. Evidence is pending for all rows.

| ID | Stage · priority | User need and acceptance check | Initial state |
| --- | --- | --- | --- |
| [SEC-01](https://github.com/Nitsh-kumar/memhush/issues/1) | M1 · P0 | Keep data private on disk. Reopen after restart with the correct key. Wrong or absent keys leave data intact. Check database, WAL, temporary files and logs for synthetic plaintext | Ready |
| [SCOPE-01](https://github.com/Nitsh-kumar/memhush/issues/2) | M1 · P0 | Keep projects separate. Two same-named roots have different identities. Unknown roots fail closed. Counts and guessed IDs leak nothing across projects | Ready |
| [RUN-01](https://github.com/Nitsh-kumar/memhush/issues/3) | M1 · P0 | Test bounded single-writer queue and all [retry cases](protocol.md#required-failure-tests) with synthetic fixtures. Reject expired, conflicting and unknown tickets. Repeat with real operations in M2 | Planned |
| [LOCK-01](https://github.com/Nitsh-kumar/memhush/issues/4) | M1 · P0 | Lock during queued writes, active reads and background work. Verify no late delivery, closed handles and explicit unlock after restart. Test missing keys and interrupted or incompatible migrations | Planned |
| [FACT-01](https://github.com/Nitsh-kumar/memhush/issues/5) | M2 · P0 | Save and find explicit facts offline with provenance. Test both time axes and history. Confirm exact revision locally. Future, retroactive and rollback edits clear approval. Recheck eligibility when scheduled changes take effect | Planned |
| [LIFE-01](https://github.com/Nitsh-kumar/memhush/issues/6) | M2 · P0 | Forget across history, pins and indexes. Reject old retries after forget, ticket cleanup, purge and restart. Repeat after vector indexing lands | Planned |
| [FIND-01](https://github.com/Nitsh-kumar/memhush/issues/7) | M3 · P0 | Freeze the [evaluation set](roadmap.md#evidence-to-collect-without-telemetry) in M1. Require 18 of 20 top-five hits offline and all exclusion checks, including 10 of 10 empty answers for unrelated queries against populated projects in both search modes. Missing weights preserve keyword search without downloading | Planned |
| [HOST-01](https://github.com/Nitsh-kumar/memhush/issues/8) | M3 · P0 | Test two adapters including a persistent synthetic client. Exercise default denial, independent grants, revocation, lock and reconnect. Deny agent corrections. Verify SessionStart excludes unapproved revisions after edits, scheduled changes and rollback | Planned |
| [HOST-02](https://github.com/Nitsh-kumar/memhush/issues/9) | M3 · P0 | Map recall, search, save, forget and status to Claude Code. Require distinct forget permission. Deny grant changes and purge through adapters. Test the shell warning and demonstrate same-account CLI authority with a disposable fixture. No malicious same-account isolation claim | Planned |
| [REL-01](https://github.com/Nitsh-kumar/memhush/issues/10) | M4 · P0 | Install, diagnose, lock and remove the app on a clean account. Explain key loss and verify uninstall preserves data unless purge is explicitly requested | Planned |
| [REL-02](https://github.com/Nitsh-kumar/memhush/issues/11) | M4 · P0 | Complete the day-seven scenario offline. Verify no engine network attempts, disk-full behavior, hook timing and the privacy checks in the roadmap | Planned |

## First iteration

**Demo goal** — store a synthetic marker, restart, retrieve it with the correct key and show that locked access and a second project cannot read it.

1. **SEC-01** · Create a minimal Rust workspace for core and storage. Prove SQLCipher, FTS5 and WAL coexist in the target build. Verify ordinary SQLite cannot read the fixture. Record build commands and results.
2. **SEC-01** · Add an isolated test key provider and a macOS Keychain adapter. Test first initialization, restart, missing key and wrong key. Use disposable test entries only.
3. **SCOPE-01** · Resolve explicitly registered roots and test duplicate names, nested roots, path aliases and unknown paths. Exercise scoped reads and counts against the encrypted fixture.
4. **Review** · Demonstrate the above, document limitations and estimate the remaining M1 daemon and hook work. Resolve D3 before building on the storage choice. Freeze the M1 retrieval fixtures before tuning.

## Maintaining the register

Move items through Planned → Ready → In progress → Verified. Mark a blocked item with its dependency and next action. Verified requires linked passing evidence, updated user-facing behavior and a review of affected privacy boundaries. Reopen a row when a regression invalidates evidence.

For each new decision record the date, decision owner, alternatives, rationale, affected IDs and what would trigger reconsideration. For each review record the build tested, demonstrated IDs, failures, decisions and next demo. Record live review evidence on GitHub and keep design decisions here.
