# Memhush

Memhush is an early-stage Rust project for private, local-first agent memory. The design targets an encrypted SQLite store and optional agent adapters, starting with Claude Code.

[Release checklist](https://github.com/Nitsh-kumar/memhush/issues/15) · [Roadmap](docs/roadmap.md) · [Milestones](https://github.com/Nitsh-kumar/memhush/milestones) · [Issues](https://github.com/Nitsh-kumar/memhush/issues) · [Contributing workflow](docs/github.md)

Read first: `docs/requirements.md` (register), `docs/architecture.md`
(trust/storage), `docs/protocol.md` (daemon contract), `docs/roadmap.md`.

## Status

Development build for synthetic data only. The daemon starts locked and supports encrypted initialization, explicit unlock, project registration and lock. The CLI can save, search, recall, correct, inspect, pin and forget explicit facts inside registered projects. Project purge is local only. Host integration is in development. See the [local readiness report](docs/evidence/v1-readiness.md).

## Local development commands

Use only a synthetic test setup. The daemon needs a physical absolute `MEMHUSH_SOCKET` in an owner-only 0700 directory outside checkouts. For encrypted operations on macOS, set `MEMHUSH_KEYCHAIN` on the daemon to the absolute path of a dedicated disposable Keychain. Never use personal entries. The CLI needs only the socket setting.

- `memhush doctor` checks the private socket and protocol. `memhush status` reports daemon lock state.
- `memhush init` requires confirmation. Losing the only key makes the store unrecoverable. Agent integrations start disabled. A shell under the same account can administer the store.
- `memhush unlock` opens the encrypted store. `memhush register ROOT` previews the resolved project directory before confirmation. This grants no agent access.
- Run `memhush save` inside a registered project and provide explicit UTF-8 text on standard input. The CLI returns the fact and revision IDs as JSON. Input must contain 1 to 8,192 bytes, including any trailing newline.
- Run `memhush correct FACT_ID --effective-at UTC` with the replacement text on standard input. Use a UTC timestamp such as `2026-01-01T00:00:00.000000Z`. Even a future correction clears pin approval immediately. If the reply is lost, reuse the printed ticket, original timestamp and exact input.
- Run `memhush search` or `memhush recall` with a query on standard input. Both currently use lexical matching. Use `--k N` to request 1 to 20 results. The default is 5.
- Run `memhush pin FACT_ID REVISION_ID` to approve an exact current revision, or `memhush unpin FACT_ID REVISION_ID` to remove that approval. A correction clears approval even when it restores earlier text.
- Run `memhush history FACT_ID` to read a page of revisions. When `next_sequence` is non-null, pass that value to `--after-sequence` for the next page.
- Run `memhush forget FACT_ID` to remove that fact, its history, approval and search entries. If the reply is lost, reuse the original ticket and fact ID.
- Run `memhush generation` to inspect the project ID and generation before deletion. **`memhush purge --confirm` removes all facts, approvals, grants and tickets in the current registered project.** It preserves the registration and advances its generation. These commands do not guarantee physical erasure from storage media.
- After an unconfirmed purge, run `memhush generation` in the original project. Only the same project ID and a higher generation confirm that the old generation was removed. Newer data may exist. Never repeat purge to resolve uncertainty.
- `memhush lock` closes the store. Every restart starts locked.

If a save reply is lost, use the printed `memhush save --ticket TICKET` command from the same project with the exact original input. Keep the original ticket for that save. If the ticket has expired, check the project before deciding whether to start a new save. See the [test harness and interrupted initialization guidance](docs/harness.md).

## Build and test

Run `make verify` for all local gates. Run `make plan` to inspect tasks. See [the agent harness](docs/harness.md) for Codex and Antigravity worktrees, test commands and review handoffs.

## License

Memhush is licensed under [Apache 2.0](LICENSE). The bundled [Matt Pocock skills](.agents/MATT-POCOCK-LICENSE) and [Lauren Tan pstack skills](.agents/PSTACK-LICENSE) retain their MIT licenses.
