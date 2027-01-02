# Confirm exact revisions from the CLI
Status: ready-for-agent
Scope: crates/pm-cli
Blocked by: 04-cli-lifecycle

Local dispatch for [FACT-01](https://github.com/Nitsh-kumar/memhush/issues/5).

Test and implement `memhush pin FACT_ID REVISION_ID [--ticket TICKET]`
and `memhush unpin FACT_ID REVISION_ID [--ticket TICKET]`. Both require
explicit IDs. Submit memory.pin with the correct enabled flag under a
local project session. Reject mismatched receipts and malformed arguments.
Exercise denial, ticket recovery and no text disclosure. The coordinator
owns real daemon integration, manifests and shared contracts.
