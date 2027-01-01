# Memhush

Memhush is an early-stage Rust project for private, local-first agent memory. The design targets an encrypted SQLite store and optional agent adapters, starting with Claude Code.

[Release checklist](https://github.com/Nitsh-kumar/memhush/issues/15) · [Roadmap](docs/roadmap.md) · [Milestones](https://github.com/Nitsh-kumar/memhush/milestones) · [Issues](https://github.com/Nitsh-kumar/memhush/issues) · [Contributing workflow](docs/github.md)

Read first: `docs/requirements.md` (register), `docs/architecture.md`
(trust/storage), `docs/protocol.md` (daemon contract), `docs/roadmap.md`.

## Status

M1 skeleton. No storage, encryption or embeddings implemented yet.
`pm-daemon` answers `memory.health` over a Unix socket only.
The next M1 step is the SQLCipher + Keychain + FTS5 spike (SEC-01).

## Build and test

Run `make verify` for all local gates. Run `make plan` to inspect tasks. See [the agent harness](docs/harness.md) for Codex and Antigravity worktrees, test commands and review handoffs. The health fixture uses serde_json. Storage and search remain unverified.

## License

Memhush is licensed under [Apache 2.0](LICENSE). The bundled [Matt Pocock skills](.agents/MATT-POCOCK-LICENSE) and [Lauren Tan pstack skills](.agents/PSTACK-LICENSE) retain their MIT licenses.
