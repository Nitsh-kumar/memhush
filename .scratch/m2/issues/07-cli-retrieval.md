# Local CLI search and recall
Status: ready-for-agent
Scope: crates/pm-cli
Blocked by: 06-cli-pin

Local dispatch for [FACT-01](https://github.com/Nitsh-kumar/memhush/issues/5).

Implement `memhush search [--k N]` and `memhush recall [--k N]` with
explicit UTF-8 query on stdin. Test first. Keep queries out of args and
diagnostics. Validate k from 1 to 20, default 5, use local project sessions
and validate the matching response before printing JSON. Include malformed
response, denied access, success and no-match tests. The coordinator owns
the actual daemon test and contracts.
