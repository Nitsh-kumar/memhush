# Memhush product roadmap

**Current stage — M1 preparation.** V1 targets an individual developer on one machine. The first proposed platform is macOS and the first optional integration is Claude Code. The harness and health fixture exist. The encrypted engine remains unverified.

Start with the [requirements and backlog](requirements.md). The [architecture](architecture.md) explains technical choices. The [original design](design.md) preserves the initial proposal. Where they differ, follow recorded product decisions and keep proposed choices open to testing.

## What success looks like

On Friday a developer saves “Use SQLite for the offline queue” in project A. A week later they ask “What did we choose for buffering?” and find the decision with its source, even after a restart and without internet. Project B cannot find it. The developer can change the decision, revoke agent access and remove the memory.

## User journey

| Moment | What the developer does | What Memhush must make clear |
| --- | --- | --- |
| Evaluate | Read the privacy summary before installing | What stays local, what an agent may send onward, and limits of protection on an unlocked machine |
| Set up | Initialize storage and confirm a project root | Key loss consequences, encryption state, selected root and all integrations off |
| First value | Save one decision explicitly and retrieve it from the CLI | Exact text, source, project and stable ID. Raw recording is deferred |
| Return | Restart, search by meaning and inspect the result | Current revision, provenance and whether semantic search is available |
| Connect | Grant one agent read access for A | Preview the scope and disclosure risk. Saving and automatic pin sharing remain separate. Explain same-account shell access |
| Change course | Correct a decision, revoke access or lock storage | Show what changed. Existing sessions lose future access. Copies already shared may remain |
| Leave | Forget a fact, purge a project or uninstall | Distinguish uninstall from data removal and confirm destructive operations |

## Delivery sequence

The provisional range is 8–12 weeks for one full-time developer, excluding the personal agent, additional operating systems and key recovery. Plan by demonstrated outcomes. Estimate dates after the first storage experiment establishes build complexity and available capacity. Each stage depends on the previous exit check.

| Stage | Demo and exit check | Coverage |
| --- | --- | --- |
| M1 · Private foundation | Initialize, restart and unlock an encrypted store. Deny wrong keys, isolate two projects and retry a synthetic write exactly once. Test lock and migrations and freeze the retrieval set | SEC-01, SCOPE-01, RUN-01, LOCK-01, FIND-01 fixtures |
| M2 · Local alpha | Save, find by keyword, correct, pin and forget a decision entirely from the CLI. Demonstrate purge after restart | FACT-01, LIFE-01 |
| M3 · Integration beta | Find the same decision by paraphrase offline. Connect Claude Code, grant read only, then revoke mid-session. Demonstrate denied paths and reconnect a second long-lived test client. Verify key-loss warnings before beta | FIND-01, HOST-01, HOST-02 |
| M4 · Release candidate | Install on a clean account, complete the week-long scenario, run failure tests, verify removal instructions and publish the test report locally | REL-01, REL-02 and all earlier checks |
| After v1 | Review voluntary feedback before adding another host, extraction, backup or a larger vector index | Separate proposals with evidence and privacy review |

**First usable product is M2.** Start the seven-day trial on a fixed release candidate. Repeat affected checks after changes. A simulated clock is useful during development but does not count as the week-long trial.

## How we manage the work

- **Intake.** File requests in GitHub Issues with a user problem, acceptance example, scope, priority and owner. Check for duplicates and describe any data newly stored or shared.
- **Prioritize.** Fix privacy and data-loss risks first, then unblock the next user demo. Keep one active milestone. A new v1 commitment names the work it displaces or its effect on timing.
- **Build and review.** Pick the next ready item, reference its ID in tests and changes, and demonstrate both success and failure. Keep fixtures synthetic and reports free of private content.
- **Weekly review.** Walk through the working demo, failed checks, open decisions and next items. Update this roadmap only when scope or sequence changes. [GitHub Issues](https://github.com/Nitsh-kumar/memhush/issues) owns current status.
- **Decision rights.** The founder owns product scope, privacy tradeoffs and release approval. The engineering lead owns technical proposals, tests and evidence. The product lead maintains the register and review notes. These are roles, not staffing assumptions.
- **Release.** Require every mandatory check to pass on the candidate. Block release on cross-project leaks, plaintext memory, unauthorized disclosure or loss of acknowledged writes. If found after release, disable the affected integration or stop writes, preserve encrypted data, and verify compatibility before reverting a build. Never automatically downgrade a database.

## Evidence to collect without telemetry

Use local test runs and voluntary walkthroughs. Record build, machine, fixture version, exact steps, expected and actual results, and evidence links. Never collect user prompts for analytics.

- Run the full permission matrix and require zero unauthorized results. Check absence of raw capture hooks, revoked sessions, missing keys and guessed IDs.
- In M1, before tuning, freeze 20 synthetic paraphrase queries with expected IDs and plausible distractors. Require the correct result in the first five for at least 18 queries. Add separate negative cases for empty scopes, forgotten and superseded revisions and facts only in another project. Require zero ineligible results and empty results when no eligible facts exist. Freeze 10 additional no-match queries against populated projects containing only unrelated eligible facts. Require empty results on all 10 in hybrid and lexical-only modes. Score these separately from the 20 positive queries. Compare keyword and hybrid results on the same fixtures.
- Measure hook p50, p95 and p99 across 1,000 invocations including startup, separately for healthy, busy and unavailable daemon states. Proposed p95 budget is 50 ms per state.
- In a clean-account walkthrough record time to first successful local recall and any assistance needed. Ask the tester which agent can see the fact. Use incorrect answers to improve consent wording.
