# Memhush V1 release readiness

**Hold at M1.** No P0 has complete acceptance evidence. No candidate, installer, release tag or trial build exists. Use [GitHub #15](https://github.com/Nitsh-kumar/memhush/issues/15) for live status. This local record maps the [register](../requirements.md) to [protocol](../protocol.md) checks. All data must be synthetic.

## Traceability

Every row is P0. The evidence column names partial checks available in the tree. The last column describes the full acceptance target for sign-off. An empty implementation cannot pass by returning no data.

| Stage and ticket | Dependencies | Evidence available | Required acceptance and denial cases |
| --- | --- | --- | --- |
| M1 [SEC-01](https://github.com/Nitsh-kumar/memhush/issues/1) | D3 approved | pm-daemon/tests/bootstrap.rs, pm-store/tests/{encryption,vault,keychain}.rs and scripts/tests/test_socket.py | Initialize once after key-loss consent. Verify SQLCipher, FTS5, live WAL and FULL sync. Restart locked, explicitly unlock and read. Reject ordinary SQLite, missing and wrong keys with original data intact. Test disposable Keychain entries. Before M3 beta, discard the only disposable key and prove unrecoverable loss without replacement or reinitialization (D5). Scan DB, sidecars, temp and logs for a marker. Verify 0700 directory, 0600 files and socket, reject unsafe owners, modes, links and second daemon. |
| M1 [SCOPE-01](https://github.com/Nitsh-kumar/memhush/issues/2) | Human review, encrypted fixture for isolation | #12 pm-core/tests/scope.rs and pm-store/tests/{registration,vault}.rs | Register confirmed canonical roots idempotently, distinct same-name roots, aliases, deepest nested component, sibling prefixes, unknown and ambiguous denial. Check scoped counts, history, pins, search before ranking, edits, deletion and guessed IDs indistinguishable from missing IDs after restart. |
| M1 [RUN-01](https://github.com/Nitsh-kumar/memhush/issues/3) | #1 | None | Bound writer and pending tickets. Kill after commit before response, reconnect with original tuple, one effect and same receipt. Changed payload conflicts. Reject wrong principal, project, method, deadline, expired, unknown and pruned tickets. Revoke or lock while queued. Repeat with M2 writes and M3 indexing. |
| M1 [LOCK-01](https://github.com/Nitsh-kumar/memhush/issues/4) | #1 | scripts/smoke.sh locked health, vault.rs v1 upgrade and incompatible version rejection | Serialize lock with commit and delivery. Cancel queued writes, reads and workers, invalidate sessions, close handles and clear caches and keys. Failed close stays disabled. Explicit local unlock after restart. Interrupt migration, prove rollback and retry with grants and facts preserved. Reject incompatible versions unchanged. |
| M2 [FACT-01](https://github.com/Nitsh-kumar/memhush/issues/5) | #2, #3, #4 | pm-core future_correction_does_not_change_today | Offline CLI save, keyword recall and paginated history with stable IDs, exact provenance, effective and recorded cutoffs and tied timestamps. Reject empty and oversized text. Only local exact-current confirmation. Future, retroactive and rollback edits clear pins. Recheck at scheduled transition. |
| M2 [LIFE-01](https://github.com/Nitsh-kumar/memhush/issues/6) | #5 | pm-store append_then_forget in memory | Forget removes revisions, pins, FTS and vectors. Race indexing. Reject retries immediately and after cleanup. Confirm local purge, clear grants and tickets, advance generation atomically. Simulate lost reply and inspect fresh generation. After restart reject old and substituted generations. Repeat with M3 vectors. |
| M3 [FIND-01](https://github.com/Nitsh-kumar/memhush/issues/7) | #5, #6 | #13 eval/test_validate.py and frozen input digest only | Freeze thresholds on separate development data. Compare offline lexical and hybrid top five on identical inputs. Require 18/20 hybrid hits and 10/10 unrelated empty answers per mode. Zero foreign, forgotten or superseded results. Empty scopes return nothing. Missing weights preserve lexical search with no download. |
| M3 [HOST-01](https://github.com/Nitsh-kumar/memhush/issues/8) | #6 | #12 Grant defaults only | Exercise two adapters including persistent client. Independent project, host and operation grants. Revoke at admission, commit and delivery, invalidate tickets, lock and reconnect. Deny agent corrections. SessionStart requires recall and automatic sharing, exact approval after edits and scheduling, newest first, whole quoted facts within 4 KiB. |
| M3 [HOST-02](https://github.com/Nitsh-kumar/memhush/issues/9) | #7, #8 | None | Exercise Claude Code recall, search, save, forget and status. Separate forget permission. No content on write-only access. Deny model authority overrides, grants and purge. Verify onward disclosure and shell warnings, trusted enrollment and disposable same-account CLI demonstration. Check silent hook failures and absence of raw capture. |
| M4 [REL-01](https://github.com/Nitsh-kumar/memhush/issues/10) | #9 | pm-cli unknown_command_fails_without_printing_user_input only | Clean account install, first recall timing, consent comprehension, diagnostics redaction, key-loss warning, lock and removal. Preserve data on uninstall, erase only with explicit purge. |
| M4 [REL-02](https://github.com/Nitsh-kumar/memhush/issues/11) | #10 | None | Fixed build, real seven-day offline recall with restart, project denial, correction, revoke and removal. Monitor engine network attempts, disk full and acknowledged writes. Repeat privacy suite. Measure startup-inclusive hook p50/p95/p99 over 1,000 calls per healthy, busy and unavailable state. Proposed p95 budget 50 ms each. |

## Engineering gates

- Run make unit, make integration, make smoke and make verify. Worker branches also require make audit. CI runs make verify on macos-latest and ubuntu-latest. Require both on the candidate revision and independent reproduction before merge.
- Health checks cover persistent connections, concurrent clients, newline framing, UTF-8 and the 64 KiB frame limit. Verify session binding through session.open and protected operations when available. IDs are bounded at 256 UTF-8 bytes. The health fixture disconnects after 60 seconds idle or two seconds to assemble a frame. The 32-client limit is provisional and separate from the required single-writer queue.
- Add encrypted restart and fault injection fixtures, offline network observation, permission matrix, retrieval scorer, lifecycle end-to-end tests, hook latency runner and clean-account installation procedure as their dependencies land. The current suite cannot certify these gates.
- D3 is approved for implementation following independent experiment review. Confirm supported platform and performance threshold before sign-off. No plaintext fallback, raw capture, telemetry, recovery or automatic database downgrade.
- Block release for unauthorized disclosure, project leakage, plaintext, lost acknowledged writes, open security findings, missing tests or missing independent review. Require all four milestone demos, the real trial, sanitized evidence, supported CI and founder approval.

## Fixture integrity

The M1 baseline SHA-256 for eval/golden.jsonl is
`6614b0d89a7463e9a732a377ef578575f760689a5e0d0b52ad18dc6558d12702`.
The ten negative rows repeat the same pasta question with different numbers. They provide limited semantic diversity. Preserve the frozen examples and seek review before changing the benchmark. No recall score has been measured.

## Local verification record

Base `64e416819d8510eef0305ae18e86439d5fa271549cb7ad879715b0941f07b3b7`.
Combined code revision `eed840856efc524ea2c956b943de5822aae91df4ebab0edd280a56828dc10f1b` on integration/m1-readiness. Local macOS arm64, Cargo 1.100.1 and Python 3.14.11. GitHub status and protected main remain unchanged.

| Ticket and tested revisions | Reproduction and outcome |
| --- | --- |
| Baseline #15 at 64e4168 | make verify passed after authorization for the temporary Unix socket. The sandbox initially denied bind. |
| #12 at 839210b and #13 at dd241fc | Separate workers passed make audit and make verify. Independent review reproduced constructor identity, 20 denied grant pairs, and ten validator tests. Disposable faulty inputs failed. Neither task verifies the parent requirement. |
| #15 at c1eb7c0, aed20e3 and combined 8decff6 | An injected failing evaluation test previously escaped make unit. The new discovery step detected it. A changed query passed format validation and failed the new digest gate. Independent review added the missing D5 pre-beta check. Combined make verify passed. |
| #1 at 06261b8 | The encryption test initially lacked a live WAL. Default creation also produced a 0644 sidecar. Explicit WAL and exclusive 0600 file creation in a 0700 directory passed. Checked private live files, memory temp mode, FULL sync, writer output, restart, ordinary SQLite rejection, absent and wrong keys, unchanged DB bytes and correct FTS result. Both reviewers reproduced the experiment. |
| #2 at b44d0b3, ac86631 and a8074a5 | Run ./scripts/cargo test --locked --workspace --test scope --test registration. Nested selection and UUID format failed before implementation. Review moved policy to pm-core. Relative roots now return Invalid. All six tests passed. |
| #1 at 643e65d and 2d8f2cc | The socket tests now in make smoke reproduced a 0755 socket, unsafe paths and failure to restart after kill before fixes. Review identified a replaceable ancestor. Both reviewers confirmed all ten socket checks after repair, including unrelated listener preservation and version and unknown-field denial. |
| Combined 2d8f2cc | make verify passed including make unit, make integration, make smoke, formatting, Clippy with warnings denied, doc tests, planning and fixture validation. 34 Python tests and 12 Rust tests passed, plus the locked health probe. No ignored Rust tests. |
| #1 at f1fc44f, 98a6738 and c6f7a83 | make smoke covers 16 socket cases including persistent clients, framing and stalled requests. The encryption experiment also checks reader output and rejection after synthetic key loss. |
| #1 at 0e78ad7, 62d6036 and 7ac7efe | ./scripts/cargo test --locked -p pm-store --test keychain --test vault covers create-only Keychain entries, missing consent, unsafe storage, explicit unlock, failed key persistence and loss without reinitialization. |
| #2 at b31fefe, e9f891b and 63d89a0 | Vault tests reproduce encrypted registration and v1 migration. Missing unique constraints and case-insensitive lookup could undermine identity. Tests now require unique keys and exact canonical matches. |
| #1 and #2 at 4c39cd3 and 504826f | Bootstrap tests cover restart locked, explicit unlock and persistent registration. Review identified default Keychain access and duplicate consent fields. Removed the fallback and denied duplicate keys. make verify passed at 504826f with 19 socket tests including denial without configuration. |
| #1 at 62122e9 and eed8408 | ./scripts/cargo test --locked --workspace --test bootstrap --test vault passed 12 tests. After seeding a project and killing the daemon, a wrong key triggered checkpoint on close. Deferring that checkpoint until validation preserved both database and pending WAL bytes on denial. Original-key restart restored the same identity. Both reviewers reproduced the fix. |
| Combined eed8408 | make verify passed with 43 Python and 26 Rust tests, locked health, formatting, Clippy, doc tests, planning and frozen input checks on macOS. No Rust tests ignored. |

### Limits and decisions

#14 still needs reproduction on integrated main. The local reviews used the integration branch and isolated worker revisions. No external evidence was posted. No supported-platform CI result is available for this local revision.

SEC-01 storage acceptance passed locally with synthetic fixtures. The daemon tests check live database and sidecar permissions, a synthetic project marker in files and captured output, and an empty isolated temporary directory at inspection. These snapshots cannot exclude temporary files removed earlier. The separate FTS5 experiment checks synthetic content. Repeat scans when fact writes land. Disposable macOS Keychains only, with an explicit absolute path and no personal credentials. Other platforms lack a daemon key provider. Setup warnings and the full pre-beta walkthrough remain outstanding.

No persistent fact isolation, mutation queue, retry recovery, end-to-end lifecycle, hybrid evaluation, hook timing, installer, disk-full test or seven-day trial has passed here. No release artifact was built.
