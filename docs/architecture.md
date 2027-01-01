# Memhush v1 architecture proposal

For review alongside [the original design](design.md). This document proposes changes before implementation. See the [verification record](evidence/v1-readiness.md) for implemented controls and open checks.

## Product promise

A developer can save a decision in one project, restart their machine, and find it a week later without a network connection. Another project sees none of it. The developer can inspect what was saved, decide which hosts may receive it, and remove it from future recall.

The first release targets one local OS account on a Unix machine. Each account owns its daemon and data directory. Shared servers and mutually untrusted applications under the same account are outside this trust model.

**Decided — users control agent integration.** Memhush stores memories locally. Users choose whether and how to connect Claude Code or any other agent, including cloud-backed agents. The [Claude Code hook reference](https://code.claude.com/docs/en/hooks#add-context) explains that hook context enters a model request. The engine can run offline while its host sends a memory to a remote provider. This applies to MCP results too. Offer local CLI access by default. Before enabling host access, explain this consequence and let the user choose a project and host. Users who want device-only access can leave all integrations disabled. Installing an adapter grants no access.

| User choice | Initial setting | Effect |
| --- | --- | --- |
| Save a fact from the CLI | Available | Store only the supplied text in the selected project |
| Allow an agent to save facts | Off | Permit explicit saves without granting recall or raw capture |
| Allow an agent to forget facts | Off | Require a separate grant for deletion within the selected project. Project purge remains local |
| Allow a host to recall | Off | Permit scoped MCP reads for that host and project |
| Include pins at session start | Off | Requires host recall permission and a user-confirmed pin |

Apply the same controls to every adapter. For example, a user can allow Claude Code to save facts in one project while denying it recall, and allow another agent to recall there without recording its prompts. Revoking a grant blocks subsequent requests, including those from existing sessions.

Store the sole grant registry in the encrypted database outside checkouts. A checkout cannot opt itself in. V1 has no global sharing or raw recording. Explain that prior disclosures, host transcripts and user backups are outside Memhush's control.

## Trust boundaries and components

~~~text
Local user ── pm-cli ────────────────────────┐
Claude Code ── pm-hook / pm-mcp ─────────────┤
                                             ▼
                               pm-daemon on a Unix socket
                               resolve scope → check policy
                                  │                  │
                                  ▼                  ▼
                          pm-store             pm-embed
                       SQLite + FTS5         local model files
~~~

Use pm-core, pm-store, pm-embed, pm-daemon, pm-cli, pm-hook and pm-mcp. See the [v1 daemon contract](protocol.md) for operation permissions, schema and replay rules. Keep IDs, validation, scope and policy rules in pm-core. Only the daemon opens the database. Hooks never persist payloads. The CLI manages local configuration and sends data operations through the daemon.

- Use an owner-only data directory (0700) outside checkouts. Restrict socket, configuration, database, sidecars to the owner (0600). Reject unsafe ownership, symlinks and permissive paths before accepting input. Hold an exclusive instance lock before replacing a stale socket.
- Treat the OS account as trusted. A process running as that user may read files or imitate an adapter. Socket permissions and host labels cannot isolate a malicious same-account client. Grants constrain cooperative adapter requests only. A same-account shell can run administrative CLI commands. Warn during setup and exclude untrusted shell-capable hosts unless isolated as described in the daemon contract.
- Log only operation names, timings, error codes and counts. Exclude text, queries, paths, embeddings and request bodies from errors and diagnostics. Never send telemetry. Provision a pinned, checksum-verified model from local files during setup. Missing weights must never trigger a download.

## Encryption at rest is required in v1

This decision supersedes the deferral in sections 1 and 8 of the original design. Protect memory content and derived data from someone who obtains the stored files without the key. File sizes and timestamps may remain visible. Encryption cannot protect an unlocked process or data already sent to a host.

D3 implementation approved for M1

- Use [SQLCipher](https://www.zetetic.net/sqlcipher/design/) for SQLite, including encrypted WAL page data. Keep FTS, vectors, project paths and grants in the encrypted database. Use memory-only temporary storage. Keep host enrollment and consent checks in the daemon.
- On explicit initialization, generate a random database key using the OS random source and store it in the OS credential store, starting with macOS Keychain. Keep keys out of configuration, arguments and logs. Verify SQLCipher is active and read the keyed schema before serving requests.
- If the key is unavailable or invalid, return a locked status. Never recreate an existing database, silently replace a key or fall back to plaintext. Hooks must exit quietly without prompting. Losing the only key makes stored memories unrecoverable. Explain this at setup.
- Never spool payloads. An unavailable daemon leaves explicit writes unconfirmed. A timeout after submission has an unknown outcome. Use the original mutation ticket to retry.

### Lock and upgrade lifecycle

Start locked after every launch. Only explicit local unlock opens the keyed database. No host or background task can unlock it. Serialize lock with commits and result delivery. Finish already committed writes, reject queued operations, suppress undelivered reads, cancel workers, invalidate sessions, close readers and database handles and clear keys and caches before acknowledging lock. A failed close leaves access disabled. Reconnect after unlock.

V1 offers no key recovery. Warn before initialization and test key loss on disposable data before beta. For upgrades, verify the keyed schema version before writes. Reject newer or unsupported versions unchanged. Apply supported migrations with their version update in one transaction before serving clients. Interrupt migration in tests and verify rollback, reopening and retry with preserved grants and facts.

M1 must reopen an encrypted fixture after explicit unlock, reject missing and incorrect keys without changing data and verify ordinary SQLite cannot read it. Inspect the database, live WAL, sidecars, temporary files and logs for a synthetic marker.

## Request and data flow

### Resolve identity before reading or writing

Register a random project ID against a user-confirmed canonical root. Use a friendly slug only for display. Confirm the root during setup because a parent Git repository can include several unrelated projects. Resolve the most specific registered root by path components. Unknown or ambiguous roots fail closed, including in the hook. Never fall back to global scope.

Adapters supply host context independently of model tool arguments. Bind sessions and agents to their project and host. The daemon validates that context against the registry and grants on every request. Apply scope to counts, history, pinning, deletion and candidate selection before ranking. Fetching by UUID alone must never bypass scope. Return the same response for missing and inaccessible IDs.

### Save, recall and correct

V1 accepts explicit facts only. Synthetic fixtures exercise durability. No raw prompt or response hook, extraction or summary generation ships. SessionStart is the sole hook. Exit silently on failure or timeout, targeting 50 ms including startup.

Only the local user may correct a fact or confirm a pin. Agent saves create new facts. Bind approval to the exact current revision. Every correction, including scheduled changes and rollbacks, clears approval in the same transaction. Never restore a pin implicitly. At delivery require both grants and an exact match with the current revision. Skip obsolete or unapproved text. Limit output to 4 KiB of whole facts ordered by most recently confirmed first. Treat text as quoted, untrusted data.

Use a stable fact ID and immutable revisions with effective time and recorded time. A correction appends a revision referring to its predecessor in one transaction. For a given knowledge cutoff, resolve the latest recorded applicable revision at the requested effective time. A future correction must leave today's answer intact. History is opt-in and never bypasses deletion.

Start with scoped FTS5/BM25. Add the draft's 384-dimensional local model, int8 vectors with scale and model revision, flat cosine scan and reciprocal rank fusion. Persist derived vectors by revision and remove them with it. Avoid an independent persistent text cache. Reject candidates below a versioned relevance threshold before rank fusion. Calibrate thresholds on separate development examples and freeze them before evaluation. Return an empty list when no candidate qualifies. Report lexical-only mode if embedding fails. Keep model inference outside the writer transaction and recheck revision visibility before attaching results.

### Forget and recover

Treat correction and erasure differently. Forget a fact by removing its revisions, pins, FTS entries and vectors in one transaction. Invalidate queued indexing work. Keep only opaque replay guards for the retry window. Support project purge by advancing the project generation and clearing its data atomically, rejecting all old pending requests. Do not promise physical erasure from storage media.

## Proposed storage simplification

Use one SQLCipher-backed SQLite database in [WAL mode](https://www.sqlite.org/wal.html) with synchronous=FULL, a single writer and short read transactions. Acknowledge writes only after commit. Keep mutation IDs and changes in the same transaction. Checkpoint through SQLite.

This replaces the draft's additional wal.log and snapshot replay. Two logs require ordering, compaction and deletion rules for both copies. The tradeoff is losing independent replay after database loss. A checkpoint is not a backup. Revisit a separate journal only if independent rebuild becomes a requirement.

## Delivery and acceptance

See the [product roadmap](roadmap.md) and [requirements register](requirements.md) for sequencing, open decisions and verification status.

| Stage | Deliverable | Evidence required |
| --- | --- | --- |
| M1 | Rust core, SQLite store, daemon, CLI status, synthetic writes and encryption tests | A synthetic write survives restart exactly once after a lost reply. Freeze retrieval fixtures. A second project sees no facts from the first. |
| M2 | CLI save, lexical recall, history, pin, forget and project purge | Correct a fact retroactively and in the future. Verify both time axes. Retry a stale write after purge. No deleted result reappears. |
| M3 | Offline embeddings, hybrid ranking and Claude Code integration | Test missing weights with network denied. Verify no hook output without grants, independent read and write permissions, and immediate revocation during a session. Test all five MCP tools and cross-project IDs. |
| M4 | Installer, diagnostics and release tests | Run a seven-day recall scenario with the engine offline, inspect logs for seeded secrets, exercise disk-full recovery and measure hook p95 and p99 against 50 ms. |

M1 exercises the write path with a test client and health and status operations. M2 adds the user-facing CLI fact lifecycle. M3 adds agent access through the same daemon. See the [contract](protocol.md) for method definitions.
