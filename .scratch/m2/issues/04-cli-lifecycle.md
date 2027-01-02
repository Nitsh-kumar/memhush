# Local CLI correction and history
Status: ready-for-agent
Scope: crates/pm-cli
Blocked by: 01-scope

Local dispatch for [FACT-01](https://github.com/Nitsh-kumar/memhush/issues/5).

Test and implement `memhush correct FACT_ID --effective-at UTC [--ticket TICKET]`
with explicit text on stdin, and `memhush history FACT_ID [--after-sequence N]`
with one JSON page and the daemon's continuation cursor. Reuse the local
project session and original-ticket recovery. Exercise success and explicit
denial with synthetic wire fixtures. Leave manifests and the lockfile to the
coordinator. Real daemon reproduction belongs to integration review.
