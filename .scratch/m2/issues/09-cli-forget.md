# Forget one fact by explicit ID
Status: ready-for-agent
Scope: crates/pm-cli
Blocked by: 07-cli-retrieval

Local dispatch for [LIFE-01](https://github.com/Nitsh-kumar/memhush/issues/6).

Implement `memhush forget FACT_ID [--ticket TICKET]` for a registered
project. Test first with a synthetic socket. Require explicit fact ID,
strict forgotten=true receipt, lost reply guidance, replay with original
ticket and definitive denial. Never log IDs, content or input. Use the
wire method name memory.forget. The coordinator owns WriteMethod in core
and real daemon integration. Keep CLI tests independent of unmerged core.
