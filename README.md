# Memhush

Memhush is an early-stage Rust project for private, local-first agent memory. The design targets an encrypted SQLite store and optional agent adapters, starting with Claude Code.

[Release checklist](https://github.com/Nitsh-kumar/memhush/issues/15) · [Roadmap](docs/roadmap.md) · [Milestones](https://github.com/Nitsh-kumar/memhush/milestones) · [Issues](https://github.com/Nitsh-kumar/memhush/issues) · [Contributing workflow](docs/github.md)

Read first: `docs/requirements.md` (register), `docs/architecture.md`
(trust/storage), `docs/protocol.md` (daemon contract), `docs/roadmap.md`.

## Status

M1 development build for synthetic data only. The daemon starts locked and supports encrypted initialization, explicit unlock, project registration and lock. macOS tests use disposable Keychains. The SQLCipher experiment covers FTS5 and WAL recovery. Fact operations, search and host integration remain unfinished. See the [local readiness report](docs/evidence/v1-readiness.md).

## Build and test

Run `make verify` for all local gates. Run `make plan` to inspect tasks. See [the agent harness](docs/harness.md) for Codex and Antigravity worktrees, test commands and review handoffs.

## License

Memhush is licensed under [Apache 2.0](LICENSE). The bundled [Matt Pocock skills](.agents/MATT-POCOCK-LICENSE) and [Lauren Tan pstack skills](.agents/PSTACK-LICENSE) retain their MIT licenses.
