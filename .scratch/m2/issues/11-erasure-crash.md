# Reproduce lost erasure replies against disposable daemon
Status: ready-for-agent
Scope: crates/pm-daemon/src/crash.rs
Blocked by: 09-cli-forget

Local dispatch for [LIFE-01](https://github.com/Nitsh-kumar/memhush/issues/6).

Extend test-only process-kill fixtures for forget and purge. Test first.
Use disposable Keychains and synthetic data only. Kill after each commit
before its reply. Restart locked, unlock, verify forget replay returns
forgotten=true and old saves stay rejected. Confirm purge via a fresh
session and higher generation. Reject stale and substituted generations,
preserve newly written data. Keep save tests intact. No production changes.
