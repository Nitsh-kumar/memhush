# Historical design archive

**Obsolete in full.** Preserved for design history only. Do not implement the examples below. Use the [current architecture](architecture.md), [daemon contract](protocol.md) and [requirements](requirements.md).

<details>
<summary>Original sketch and earlier reconciliation</summary>

# Private Memory Engine — v1 Design

Status: decision draft, v1.1 (reconciled). Core language: Rust. First host: Claude Code.
Later hosts: Hermes (memory-provider plugin), Codex (MCP + skill), OpenClaw (plugin + MCP).

> **Authoritative where they conflict:** `docs/architecture.md` (Memhush v1
> architecture proposal). This file keeps the original sketch; the proposal
> supersedes it on encryption, storage, consent, and identity. Read both.

## 0. v1.1 reconciliation (what changed, and what is still open)

Superseded by `architecture.md`:
- **Encryption is in v1**, not v1.1: SQLCipher SQLite, key in the OS
  credential store (macOS Keychain first). No plaintext fallback, no
  silent key replacement. Locked state returns an error; hooks exit quietly.
- **One store, not two logs:** a single SQLCipher SQLite database in WAL
  mode, `synchronous=FULL`, single writer. The separate `wal.log` +
  snapshot-replay design in §4 below is dropped.
- **No disk spool:** if the daemon is unavailable, the hook drops the event.
  Capture reliability is traded for not distributing keys to hooks.
- **Consent is per host × project × operation** (capture, save, recall,
  pins, cross-project sharing — all off by default). Policy lives in
  user-owned config outside any checkout; a checkout cannot opt itself in.
- **Identity is a registry, not a guess:** random project IDs bound to a
  user-confirmed canonical root; unknown/ambiguous roots fail closed.
  Never fall back to global scope.
- **Retention:** raw events default to 7 days; explicit facts are
  user-managed. Raw events stay out of recall; v1 has no extraction.

Still open (not decided in either document):
- **Subagent promotion:** `proposals/` namespace and promotion rules
  (corroboration / confidence / user confirmation). Until decided, agents
  may only save explicit facts in a granted project scope — never global.
- **Dreaming/extraction:** no local-LLM decision, no trigger. Keep
  capture-only; dreaming remains a stub.
- **Auto-inject budget:** `SessionStart` pins need a hard token cap
  (proposed ~800 tokens, pinned first, then relevance, then recency).
- **Evaluation:** build the golden recall set in M1, before recall tuning.
- **Lifecycle:** export (Markdown/JSONL), backup/restore, and an audit
  view of per-host writes are not yet specified.

The rest of this file is the original sketch, kept for the crate layout,
data model, and protocol shape that `architecture.md` builds on.

## 1. V1 scope (cut ruthlessly)

> **Obsolete section and examples.** See [current contract](protocol.md) and [architecture](architecture.md).

In:
- Local daemon, single writer, Unix socket, newline-delimited JSON.
- Capture of raw events (no LLM extraction in v1).
- Pinned facts (user-confirmed, shown on SessionStart).
- Local embedding: `fastembed-rs`, `bge-small-en-v1.5`, 384-dim, int8 storage.
- Flat SIMD search + FTS5/BM25, fused by Reciprocal Rank Fusion.
- MCP tools: `memory_recall`, `memory_save`, `memory_search`, `memory_forget`, `memory_status`.
- Claude Code hooks: `SessionStart`, `UserPromptSubmit`, `Stop`.
- Bi-temporal facts: supersede, never overwrite in place.

Out of v1:
- HNSW, cross-encoder rerank, dreaming/LLM extraction, encryption at rest,
  multi-host daemon races beyond the single-writer queue, Go/Blood ports.

## 2. Workspace layout

> **Obsolete section and examples.** See [current contract](protocol.md) and [architecture](architecture.md).

```
private-memory/
  crates/
    pm-core/     # types, IDs, namespace rules, error types. No I/O.
    pm-store/    # WAL, SQLite schema, snapshot/compaction, search.
    pm-embed/    # Embedder trait + fastembed implementation, model pinning.
    pm-daemon/   # Unix-socket server, single-writer queue, spool handling.
    pm-mcp/      # rmcp server, tool schemas. Thin: forwards to daemon.
    pm-hook/     # Claude Code hook entrypoint. Fire-and-forget, 50 ms budget.
    pm-cli/      # install, dream (stub in v1), export, doctor.
```

Rule: adapters (`pm-mcp`, `pm-hook`) never open the store directly.
Everything goes through the daemon. Embedded mode is a later flag, not v1.

## 3. Data model

> **Obsolete section and examples.** See [current contract](protocol.md) and [architecture](architecture.md).

### Namespace
`user/global`, `project/<git-root-slug>`, `agent/<host>/<agent-id>`,
`session/<session-id>`. The adapter derives it from cwd/git root/session ID,
never from agent guesswork.

### Fact (bi-temporal)
```rust
struct Fact {
    id: Uuid,                    // stable, citeable
    text: String,
    embedding_int8: Vec<i8>,     // 384 dims, quantized
    namespace: String,
    valid_from: Timestamp,       // when true in the world
    valid_to: Option<Timestamp>, // None = current
    tx_time: Timestamp,          // when we learned it
    supersedes: Option<Uuid>,
    source: Source,              // user | claude-code | codex | hermes | openclaw | dream
    confidence: f32,             // 0..1
    pinned: bool,
    tombstoned: bool,
}
```

Recall default: `valid_to IS NULL AND NOT tombstoned`.
`include_superseded=true` returns history.

### Event (raw capture, source of truth)
```rust
struct Event {
    id: Uuid,
    session_id: String,
    host: Host,                  // claude-code | codex | hermes | openclaw
    kind: EventKind,             // prompt | response | tool_call | tool_result | session_end
    payload: String,             // raw text, truncated at capture (e.g. 8 KiB)
    captured_at: Timestamp,
    namespace: String,
}
```

Events are append-only. Facts are derived, never edited in place.

## 4. WAL and durability

> **Obsolete section and examples.** See [current contract](protocol.md) and [architecture](architecture.md).

- Append-only file `wal.log`, length-prefixed JSON frames, CRC32 per frame.
- Records: `EventCaptured`, `FactProposed`, `FactAccepted`, `FactSuperseded`,
  `FactTombstoned`, `PinnedChanged`.
- Every record carries an idempotency key (UUID). Retries are safe.
- `fsync` policy: fsync on `FactAccepted`/`FactTombstoned`; batch fsync
  every 500 ms for events. Crash recovery replays the WAL over the snapshot.
- Compaction: when WAL > 10 MiB or 10k records, write a SQLite snapshot,
  then truncate the WAL. Snapshots are derived — always rebuildable.

Store: one SQLite file (`memory.db`, WAL mode), tables `events`, `facts`,
`pinned`, plus an FTS5 virtual table over fact text. Vector search in v1 is
a flat scan over the mmap'd int8 blob, threshold: switch to HNSW only when
a namespace exceeds 5,000 facts and measured p50 exceeds 10 ms.

## 5. Language-neutral daemon protocol

> **Obsolete section and examples.** See [current contract](protocol.md) and [architecture](architecture.md).

Transport: Unix socket at `$MEMORY_HOME/daemon.sock`, mode `0600`.
One request per line, one response per line. JSON only — a future
Blood/Go client needs no Rust knowledge.

Request:
```json
{"id": "req-1", "method": "memory.recall",
 "params": {"query": "postgres migration decision", "namespace": "project/my-app",
            "k": 5, "include_superseded": false}}
```

Response:
```json
{"id": "req-1", "ok": true,
 "result": {"facts": [{"id": "...", "text": "...", "score": 0.82, "source": "user", "valid_from": "..."}]}}
```

Methods: `memory.capture`, `memory.recall`, `memory.save`, `memory.forget`,
`memory.pin`, `memory.status`, `memory.health`.

Errors: `{"id": ..., "ok": false, "error": {"code": "not_found"|"invalid"|"daemon_busy", "message": "..."}}`.
No telemetry, no network, no auth token beyond socket filesystem permissions.

## 6. Claude Code hook adapter

> **Obsolete section and examples.** See [current contract](protocol.md) and [architecture](architecture.md).

Hooks must never block the agent. Budget: 50 ms, then spool and exit.

- `SessionStart`: call `memory.recall` for pinned facts + last session summary,
  print as additional context. If daemon is down, print nothing and exit 0.
- `UserPromptSubmit`: fire-and-forget `memory.capture` (prompt). If the
  socket call exceeds 50 ms, append to `$MEMORY_HOME/spool/` and exit 0.
  The daemon drains the spool on startup.
- `Stop`: fire-and-forget capture of the final response (truncated).

Hook input is parsed from stdin JSON (Claude Code hook format). The hook
derives namespace from `cwd` (git root) and `session_id` from the payload.

## 7. Embedding

> **Obsolete section and examples.** See [current contract](protocol.md) and [architecture](architecture.md).

- Trait: `fn embed(&self, text: &str) -> Result<Vec<f32>>`.
- Implementation: `fastembed-rs`, model `bge-small-en-v1.5`, 384-dim.
- Pin model revision + SHA-256 in code. Download once, then fully offline.
- Cache by SHA-256 of text: re-embedding identical text is a bug.
- Quantize to int8 on write; dequantize only for the top-100 rerank by
  cosine over f32 in v1 (cheap at this scale).

## 8. Security and privacy (v1)

> **Obsolete section and examples.** See [current contract](protocol.md) and [architecture](architecture.md).

- Local only: no network calls, no telemetry, no cloud fallback.
- Socket `0600`, data dir `0700`. Encryption at rest is v1.1 (SQLCipher
  or `age`); v1 relies on filesystem permissions and a local-only process.

## 9. Milestones

> **Obsolete section and examples.** See [current contract](protocol.md) and [architecture](architecture.md).

1. **M1 — Capture + WAL + daemon protocol.** Hook `UserPromptSubmit` writes
   events; `memory.status` reports counts. No embeddings yet.
2. **M2 — Facts + recall.** `memory.save`, flat int8 search, FTS5 fusion,
   bi-temporal supersede, `SessionStart` injection.
3. **M3 — MCP + forget/pin.** Full tool set, spool drain, crash-recovery tests.
4. **M4 — Hardening.** Golden recall tests (LongMemEval-style, own cases),
   compaction, install command for Claude Code.

Exit criteria for v1: a user can install once, talk to Claude Code for a
week, and recall a fact from day one on day seven — with zero network calls.

</details>
