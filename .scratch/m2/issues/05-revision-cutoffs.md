# Effective and recorded revision cutoffs
Status: ready-for-agent
Scope: crates/pm-store/src/vault/reads.rs
Blocked by: 01-scope

Local dispatch for [FACT-01](https://github.com/Nitsh-kumar/memhush/issues/5).

Test and implement a scoped `Vault::revision_at` for effective and recorded
cutoffs. Select the latest commit sequence among eligible revisions. A fact
with no applicable revision returns an empty result. Missing, foreign and
stale scopes retain the history denial semantics. Test future and retroactive
changes, tied timestamps, and restart with synthetic encrypted data.
