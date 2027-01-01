# Memhush v1 independent design review

## Final disposition · 2027-01-01

**Seven of seven resolved in the design. No runtime controls verified.** The first fresh review initially found five complete and two partial. After revisions a second fresh reviewer flagged remaining contract details and archive labels. That reviewer rechecked both files after the final edits and cleared all seven findings.

| Finding | Evidence in the revised plan | Pending implementation proof |
| --- | --- | --- |
| 1 | [Trust boundary](protocol.md#identity-and-transport) | HOST-02 demonstrates the same-account shell limitation |
| 2 | [Exact revision approval](architecture.md#save-recall-and-correct) | FACT-01 and HOST-01 exercise corrections and scheduled changes |
| 3 | [Durable tickets](protocol.md#storage-and-mutation-rules) | RUN-01 and LIFE-01 replay writes across failure and purge |
| 4 | [Mandatory search evaluation](roadmap.md#evidence-to-collect-without-telemetry) | FIND-01 scores 20 positive and 10 no-match queries plus isolation cases |
| 5 | [Capture deferred](requirements.md#decision-log) | Verify absence of recording hooks |
| 6 | [Lock and upgrades](architecture.md#lock-and-upgrade-lifecycle) | LOCK-01 and REL-01 verify lifecycle and key loss |
| 7 | [V1 protocol](protocol.md) and [archive](design.md) | Test client and daemon interoperability |

Proceed to the synthetic encrypted-storage experiment. The following original findings are retained for history.

## Initial review

Reviewed on 2027-01-01. A reviewer with no prior conversation history read all four planning documents. The parent reviewer checked the findings against the documents. This is a design review only. No code or security tests have run. Recommendations below remain proposals.

**Proceed with the encrypted storage experiment using synthetic data.** The plan is suitable for that experiment. Resolve the following questions before relying on the corresponding features.

## Original findings — high priority

1. **Before daemon permissions — define what grants protect.** [The trust model](architecture.md#trust-boundaries-and-components) trusts processes running as the same OS user. [HOST-02](requirements.md#v1-register) promises agents cannot authorize themselves or purge a project. An agent allowed to run shell commands could invoke the CLI outside its adapter. Decide whether the guarantee covers cooperative adapters only. If stronger isolation is needed, design a separate enforcement boundary for reads and privileged operations. Test denied adapter requests and document what shell access permits.
2. **Before M2 — pin the approved revision.** [Corrections](architecture.md#save-recall-and-correct) retain a stable fact ID. Following that ID automatically could share edited text the user never approved. Specify who can correct a fact. Require a matching approved revision for automatic sharing. Test edits, scheduled corrections and rollbacks with an already connected host.
3. **Before durable writes — specify stale retries.** [Project purge](architecture.md#forget-and-recover) advances a generation. Require each retry to retain its original generation and mutation ID. Define expiry, payload conflicts and stale errors. Simulate a lost reply, purge, restart and delayed retry after deduplication records expire. Deleted content must stay absent.
4. **During M1 — align the release test and priorities.** [FIND-01](requirements.md#v1-register) can be deferred while the [day-seven journey](roadmap.md#what-success-looks-like) depends on finding a paraphrase. Recommend making this outcome P0. Freeze the evaluation set before tuning and add separate checks for irrelevant queries and obsolete revisions.

## Original findings — medium priority

5. **Before real capture — settle D4.** [Raw events](architecture.md#save-recall-and-correct) are excluded from recall and extraction. Use synthetic events for durability tests. Prioritize explicit saves until recording has a defined user benefit, inspection and deletion flows, and a retention decision.
6. **Before beta — define lifecycle tests.** Extend [SEC-01 and REL-01](requirements.md#v1-register) to cover manual lock during active reads and queued work, restart while locked, explicit unlock, interrupted upgrades and incompatible versions. Resolve key recovery under D5.
7. **Before daemon implementation — publish one current contract.** The [original sketch](design.md) acknowledges superseded sections but still shows a caller-selected namespace, a current-fact filter that ignores future revisions, disk spooling and model downloads. Label obsolete examples locally and publish a versioned schema with scope, revision, mutation and error rules.

## Additional roadmap check

The proposed reusable memory engine can be evaluated without building a personal agent. In M3, exercise the same daemon with a second, long-lived synthetic client alongside the Claude Code adapter. Verify independent grants, revocation during a session, lock and reconnect after restart. Keep scheduling, reasoning and external actions outside the engine. The 8–12 week estimate remains provisional pending M1 measurements and the isolation and recovery decisions.
