---
name: pstack-swarm
description: Coordinate independent Memhush tasks across local Codex and Antigravity worktrees when the user requests a swarm.
disable-model-invocation: true
---

# Local swarm

Adapted from Lauren Tan's pstack swarm workflow. See .agents/PSTACK-LICENSE.

## Frame

Define the outcome, acceptance cases, exact base commit and evidence required. Read AGENTS.md and docs/harness.md. Run make plan. Partition work into disjoint tickets. Reserve shared files and dependency changes for the coordinator.

## Fan out

One coordinator runs python3 scripts/fleet.py start with the selected ticket stems once. Assign one writer per resulting checkout using the user's chosen local CLI. Keep the configured model and permission controls. Never switch to cloud workers automatically. When native workers share a checkout, use them for read-only reviews only. Never launch nested swarms.

## Aggregate

Collect commit IDs, scope audits, test logs and unresolved issues. Independently reproduce acceptance checks against each reported commit. Inspect the diff for unintended edits. Keep blocked branches intact. Integrate approved changes sequentially and rerun make verify on the combined tree.

## Report

Summarize the tested revision, outcomes per ticket, failed or skipped gates and remaining limitations. Mark verified only with reproducible evidence.
