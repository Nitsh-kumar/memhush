# Memhush daemon contract v1

This is the implementation baseline for scope, storage and retries. [Architecture](architecture.md) defines trust assumptions. Historical examples in design.md have no protocol authority.

## Identity and transport

Use a per-user Unix socket with newline-delimited UTF-8 JSON, one reply per request, maximum 64 KiB per frame. Reject unsupported versions, unknown fields and oversize frames. Each request has v=1, a unique transport id, method and params. Except for health, initialization and unlock, operations require an unlocked daemon. Use session.open after unlock to bind a connection to local administration or a registered adapter, confirmed canonical project root and current generation. Return an opaque session ID and current generation. Never accept a model-supplied path, role, namespace, host or project ID. An adapter derives root from its launch context and uses its enrolled identity. Close the session on disconnect. After reconnect open a new session while preserving the original mutation ticket for retries.

The daemon trusts the operating system account. Role selection by trusted clients prevents accidental misuse only. A shell running as that account can act as a local administrator. Before onboarding, disclose this and require a trusted host or external sandbox that denies independent access to the CLI, socket, files and credential store. An untrusted host with unrestricted shell access is unsupported. The adapter must run on the trusted side of any sandbox.

Transport IDs occupy 1 to 256 UTF-8 bytes after JSON decoding. This leaves room for a matching reply within the 64 KiB limit, which includes the newline. Reject out-of-range IDs with invalid when the matching error fits. Close without a partial response if the ID cannot be echoed within the limit, or a frame is oversized, undecodable, incomplete or lacks a string ID. Clients must reconnect after closure and follow the original ticket rules for any unconfirmed mutation.

## Setup and session messages

All requests have the common envelope above. Use an empty params object for no arguments. The session field is required after opening a session, except for health. Bootstrap methods below run on a trusted local connection without a session. No administrative methods are forwarded from agent input. Before a project exists, use admin.register to create its registry entry. The CLI must send the exact canonical path it displayed as expected_root. If present, reject a mismatch before insertion using the same resolution as the registry write. Repeated registration of the same root returns the existing entry without changing generation.

| Method | Required params | Success result |
| --- | --- | --- |
| memory.health | none | v, locked |
| admin.init | accept_key_loss=true | initialized=true, locked=true. Refuse existing stores |
| admin.unlock | none | locked=false, schema_version. Obtain key from credential store |
| admin.lock | none | locked=true after lifecycle cleanup. Also valid before project registration |
| admin.register | root, confirmed=true, optional expected_root | project_id, generation, canonical_root |
| admin.enroll | host, trust_acknowledged=true | adapter_id bound to that host. No grants |
| session.open | root, role set to local or adapter, adapter_id required only for adapter. Local sessions may request include_project_id=true | session, generation. Return project_id only when requested by a local session. Validate enrolled adapter and canonical root. A session alone grants no data access |

The following operations require a local session. Serialize grant changes as administrative set operations, never retry them automatically. Grant keys use the enrolled host in the session's project. Permission values are save, recall, forget and automatic_sharing. After a lost grant response, inspect current permissions before a new user decision.

| Method | Required params | Success result |
| --- | --- | --- |
| admin.grant, admin.revoke | adapter_id, permission, confirmed=true | permission, enabled |
| admin.permissions | adapter_id | permissions array |

A project write means save, correct, pin, forget or purge. For either role, mutation.begin takes method (the full project write name) and returns mutation_id, generation and expires_at. Supply those fields at the top level on the subsequent write. The deadline uses UTC RFC 3339. IDs for persisted objects are UUIDs. Session handles and transport IDs are opaque strings. Generation is a positive integer starting at 1. After a lost purge response, open a fresh local session for the same root. Request include_project_id=true on both opens. A missing or changed project_id leaves the purge unconfirmed, even if a newly registered nested project has a higher generation. For matching project IDs compare the fresh generation with the original ticket. A higher value proves the old generation was purged. An unchanged value means purge is unconfirmed. Never infer that newer data was also removed.

## Operations

| Method | Parameters | Result and authorization |
| --- | --- | --- |
| memory.health | none | Protocol version and locked state only |
| memory.status | none | Return fact_count and search_modes. Include generation for local administrators only. Requires recall |
| memory.save | text | New fact and revision IDs only. Requires save. No upserts |
| memory.search, memory.recall | query, optional k from 1 to 20 | Lexical or hybrid current results with IDs, text, source, effective time and score. Requires recall |
| memory.forget | fact_id | Remove all revisions of one scoped fact. Requires forget |
| memory.pins | none | Current confirmed revisions only. Requires recall and automatic sharing. Recheck immediately before output |
| memory.correct | fact_id, text, effective_at | Local only. Return fact_id, revision_id, recorded_at and pinned=false |
| memory.pin | fact_id, revision_id, enabled | Local only. Validate revision belongs to fact and is current when enabling. Return fact_id, revision_id and enabled |
| memory.history | fact_id | Local only. Return fact_id and revisions array in ascending commit order. Each contains revision_id, prior_revision_id (nullable), text, source, effective_at, recorded_at and sequence |
| memory.purge | confirmed=true | Local only. Return purged=true and the new generation. Invalidate session after the terminal reply |

All effective_at and recorded_at fields are UTC RFC 3339 strings with microsecond precision. Text is nonempty UTF-8 up to 8 KiB. Save returns fact_id and revision_id. Forget returns forgotten=true. Search, recall and pins return a facts array. Each item contains fact_id, revision_id, text, source and effective_at. Search and recall add numeric score. Limit results to whole entries within the frame budget. Local history uses optional after_sequence and returns next_sequence (null when complete).

Local users can also invoke all project operations. Adapters expose only the five MCP methods in HOST-02 and the SessionStart pins hook. Check grants at admission, before committing a mutation and before releasing results. Serialize revocation against these final checks. Revocation invalidates outstanding tickets for that permission. Never return content from a write-only grant. Map inaccessible IDs to not_found. Use invalid, unsupported_version, locked, forbidden, daemon_busy, stale_generation, expired_mutation and conflict for other failures. Reply with matching id, ok and either result or error.code. Never echo payloads in errors.

## Storage and mutation rules

Persist the following records in the encrypted store. IDs are random UUIDs. Use UTC microseconds and a monotonic commit sequence to break ties.

- Project holds ID, unique canonical root and generation. Grants bind project, host and operation. Only the daemon edits grants. Scope every record and index by project.
- Fact holds stable ID. Revision holds unique ID, fact ID, text, source principal, effective time, recorded time, sequence and prior revision ID. Resolve applicable revisions by latest recorded sequence within the requested knowledge cutoff. Pin holds fact ID, exact revision ID and confirmation sequence. FTS and vector rows reference revision ID. Resolve scope and revision eligibility before ranking.
- Ticket holds mutation ID, project, generation, principal, method, deadline, state and, once committed, request fingerprint and minimal receipt. No raw text in receipts. The fingerprint covers validated canonical operation parameters. Keep ticket state encrypted.

Before a project write, request mutation.begin with the intended method. The daemon checks authorization, creates a durable ticket with a 24-hour deadline and returns mutation_id, generation and expires_at. Bound pending tickets per principal. The client retains this original tuple for that logical operation. Never issue a fresh ticket automatically on timeout, expiry or reconnect. A new deliberate write requires a new user or host action.

~~~json
{"v":1,"id":"r2","session":"s1","method":"memory.save","mutation_id":"d0423947-2945-492c-b13e-f3f588cfaa1c","generation":3,"expires_at":"2027-01-02T12:00:00Z","params":{"text":"Use SQLite for the offline queue"}}
~~~

Within one writer transaction validate current authority, project generation and stored ticket binding including deadline before applying changes. A generation mismatch returns stale_generation. Unknown, expired, invalidated or pruned tickets cannot create writes. Return expired_mutation. Reject altered parameters on committed retries with conflict. An identical retry returns the stored receipt without repeating the write. Commit effect and receipt together before acknowledging. Forget invalidates tickets referencing the removed fact and removes their fingerprints. Purge advances generation, clears project content, grants, derived work and tickets atomically and blocks further session requests immediately. Only the terminal purge reply may still be sent. Retain the registry generation. A lost purge reply requires checking current generation through a fresh local session or local memory.status. Never automatically repeat purge. Background jobs recheck generation and revision before writing.

## Required failure tests

- Kill the daemon after commit before reply. Unlock, reconnect and retry with the original tuple. Assert one effect. Change text and expect conflict.
- Forget the fact, retry immediately and again after ticket cleanup. Reject both. Purge, restart, reauthorize and retry an old generation. Reject it even if the client substitutes the new generation against an unknown ticket.
- Queue a write then revoke access or lock. No pending write may commit after the boundary. Race deletion against indexing and verify no result reappears.
