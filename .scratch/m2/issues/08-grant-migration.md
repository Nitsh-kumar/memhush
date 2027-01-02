# Grant preservation through interrupted migration
Status: ready-for-agent
Scope: crates/pm-store/src/vault/migration_tests.rs
Blocked by: 05-revision-cutoffs

Local dispatch for [LOCK-01](https://github.com/Nitsh-kumar/memhush/issues/4).

Preserve the v5 process-kill case. Test interrupted v7 to v8 migration
with populated grants, project and facts. Check rollback before restart,
successful retry, receipt replay, preserved grant and denied other scope.
Limit edits to this fixture. Report any production findings to coordinator.
