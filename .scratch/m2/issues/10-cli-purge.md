# Confirm project purge locally and check generation after a lost reply
Status: ready-for-agent
Scope: crates/pm-cli
Blocked by: 09-cli-forget

Local dispatch for [LIFE-01](https://github.com/Nitsh-kumar/memhush/issues/6).

Implement `memhush purge --confirm` for the current registered project only.
Require explicit confirmation. Use memory.purge and the current generation.
Validate a typed terminal reply. Never retry purge or accept --ticket.
On ambiguous loss, check the generation through a fresh session for the
same root. If unavailable provide safe guidance with original generation
and a read-only `memhush generation` command. Never claim newer data was
deleted. Test first with synthetic socket cases including denied, malformed,
lost reply, unchanged generation and higher generation. Coordinator owns
real daemon test and manifests.
