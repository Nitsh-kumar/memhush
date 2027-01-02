# Harness setup

Run `make verify` for all local gates. See the [V1 matrix and evidence](evidence/v1-readiness.md) for remaining release requirements.

## What is covered now

- `pm-core` checks effective-time selection, default denial across all five host variants and four permissions, and ID uniqueness.
- `pm-store` tests in-memory append and forget, plus confirmed canonical registration, aliases, nested roots and denial of unknown paths.
- The SEC-01 experiment uses SQLCipher with vendored OpenSSL. A clean build needs a C compiler, Make and Perl. Run `./scripts/cargo test --locked -p pm-store --test encryption` with Python 3 and ordinary SQLite available. Separate processes write FTS5 data, test reopening and denial, then verify denial after the parent discards its disposable key.
- On macOS, `./scripts/cargo test --locked --workspace --test bootstrap --test vault --test keychain` exercises the encrypted registry, isolated disposable Keychains, restart locked and wrong-key denial with a pending WAL. The bootstrap test builds the CLI offline through Cargo and checks setup consent, lock transitions, registration and redirected paths. The daemon requires an explicit absolute MEMHUSH_KEYCHAIN path. Never use personal entries. Linux runs Vault tests with disposable in-memory keys and lacks daemon unlock.
- The daemon tests cover populated scope denial and bounded request admission. `./scripts/cargo test --locked -p pm-daemon --bin memhush-daemon lock_` exercises priority lock at capacity, cancellation before commit, suppression of undelivered history and delivery of committed ticket receipts. The full daemon binary test suite on macOS also kills a disposable daemon after save, forget or purge commits before delivery. It checks save and forget replay and confirms purge through a fresh session after restart.
- `./scripts/cargo test --locked -p pm-store --lib killed_migration` interrupts disposable upgrades from v5 and v7 to v8 before commit. Both tests check rollback and successful retry with a preserved project, fact and receipt. The v7 fixture also checks that a recall grant survives without extending to another host, operation or project.
- `./scripts/cargo test --locked -p pm-daemon --bin memhush-daemon queued_adapter_save_cannot_commit` checks queued-save denial after revocation and ticket rejection after regrant. The test uses a trusted fixture identity and changes the grant directly in the vault.
- `./scripts/cargo test --locked -p pm-store --test vault fixture_denies` checks old save replay after synthetic forget, ticket pruning and purge, including a substituted generation. The tests set up lifecycle state through encrypted fixtures and use the production save API to check denial.
- `make smoke` checks locked health, socket modes, unsafe directories, exclusive startup, stale socket recovery and malformed health envelopes. Use a physical absolute path in a private 0700 directory.
- Evaluation validates the frozen fixture digest and exercises the validator CLI with malformed copies. No engine scores are produced.

## What is not covered (in order)

1. Human setup comprehension walkthrough and continuous observation of temporary files during synthetic writes.
2. Repeat cleanup, replay and revocation with enrolled adapters and background vector indexing.
3. FIND-01: run `eval/golden.jsonl` against lexical and hybrid search.
4. Hook p50/p95/p99 across 1,000 invocations including startup.
5. Repeat cross-project checks after deletion and vector indexing.

Fixtures must be synthetic. Never put real prompts in `eval/` or `tests/`.

## Parallel workflow

Run from the repository root with Git, Python 3.10+, Make and stable Rust with Clippy and rustfmt. The scripts/cargo wrapper handles rustup installations without Cargo on PATH. Just is optional.

1. Coordinator reviews the ticket scopes with `make plan`. Choose disjoint ready-for-agent tickets with verified dependencies. From clean main, run `python3 scripts/fleet.py start TICKET_A TICKET_B` once. If the work depends on reviewed changes on a clean integration branch that includes current main, add `--base FULL_COMMIT` after the ticket IDs. The runner verifies that this commit is checked out and loads ticket scope and dependencies from it. It then checks overlapping ownership and creates the worker branches from that commit. It never invokes a model.
2. In separate terminals run `cd .worktrees/TICKET_A && codex` and `cd .worktrees/TICKET_B && agy --sandbox`. Give each the prompt below. Assign additional swarm workers read-only review duties or new disjoint worktrees. Keep one coordinator. Never run multiple writers in one directory.
3. Run `make audit` in each checkout. It checks committed, staged, unstaged and untracked nonignored paths against scope. Run `make verify` in each worktree. Capture the commit and exit status. Workers leave their changes on the task branch for review.
4. Reviewer reads the ticket and diff in a fresh session, runs the relevant tests and records failures. Coordinator integrates reviewed branches one at a time on a temporary integration branch, runs `make verify` on the combined tree and advances main only after success. Remove clean merged checkouts with `git worktree remove .worktrees/TICKET_A` and likewise for other tickets. Keep failed worktrees for inspection. Update ticket statuses after cleanup.

Worker prompt

> Read AGENTS.md and the ticket matching the current task branch. Stay inside Scope. Demonstrate the failing case and the fix, run make audit and make verify, then report evidence and remaining risks. Do not push or edit shared files.

## Verification and skills

`make verify` runs Python planner and Git worktree tests, Rust unit, integration and documentation tests, formatting, Clippy, a locked daemon health request on a temporary socket, ticket loading and evaluation input validation. CI runs the same command on macOS and Linux. A sandbox may require separate permission for the local socket. A failed or skipped gate blocks sign-off.

The repo vendors six Matt Pocock skills from the local mattpocock-skills 1.3.1 distribution and five selected skills from [Lauren Tan's pstack](https://github.com/cursor/plugins/tree/6806285baa693aa11896f68bdb1b9d12d54ff779/pstack). MIT notices are in .agents/. The pstack skill names are prefixed to avoid collisions with native swarm and Matt's TDD. Use native CLI coordination where available. Cursor-specific bots, model routing and cloud automation are outside this setup. Use the local runner for a fleet of worktrees, independent of any external Fleet product.

## Assignment lifetime

Each launch writes the ticket, scope and launch commit once to `fleet.json` in that worktree's Git metadata directory. The assignment survives edits to either checkout's tickets and advances of main. Keep the worker on its original task branch. Changing status or dependencies affects new launches only. An active checkout reserves its original scope until removed. Missing assignments block scheduling and audit. Verify the launch commit and scope independently before migrating older workers. Never guess them from the latest ticket.

Audit combines the paths changed from launch to HEAD, from HEAD to the index, from the index to disk and nonignored untracked paths. An edit in one layer cannot hide a change in another. Run from the worker root. For workers created before this runner update, invoke `python3 ../../scripts/fleet.py audit` from the original checkout under .worktrees to use the coordinator's updated runner. Worktrees share local privileges, so this is an accidental-change check, not an isolation mechanism for hostile agents.

## Schema compatibility

The reviewed schema v3 requires project-scoped revision IDs and sequences. The interim synthetic schema at 9fd9a0f lacks one of these constraints. It is unsupported and fails closed. Use a fresh disposable fixture for that experimental build. Keep any existing store intact. Upgrade tests cover versions 1 through 7, including schema creation failure, receipt preservation, seeding v6 per-project counters from surviving revisions, default-off v7 grants and v8 pin storage. Deletion in the encrypted fixture leaves the sequence counter in place. The vault forget_commits test inspects encrypted FTS and ticket cleanup before a new search. The bootstrap cli_purge_after_restart test covers explicit confirmation and cross-project isolation.

## Interrupted initialization

Initialization commits and closes a fresh encrypted schema before attempting create-only key storage. If either operation returns an error, it removes only the new database whose device and inode still match the file it created. Retry initialization explicitly only when no store or key remains.

A process kill or power loss can leave an unacknowledged store. Try explicit unlock first. If it fails, keep the original database, sidecars and key entry intact. Do not replace the key, reset the schema or delete files automatically. For a confirmed disposable test setup, start again in a new private directory with a distinct test account. An existing store without its only key is unrecoverable.
