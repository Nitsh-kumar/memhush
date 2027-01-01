# GitHub Issues

[Nitsh-kumar/memhush](https://github.com/Nitsh-kumar/memhush/issues) owns the backlog, reviews and status. Use the [workflow guide](../github.md) and check for duplicates before filing. Read issues with `gh issue view NUMBER -R Nitsh-kumar/memhush`. Only post public changes when authorized. Keep evidence synthetic and redact local identifiers.

## Local worker assignments

The coordinator uses .scratch/<feature>/issues/NN-slug.md as a dispatch snapshot for the worktree runner. Link each snapshot to its GitHub issue. Record one Status, Scope and Blocked by line in a contiguous header after the title. Use unique ticket stems for dependencies. Mirror reviewed changes before launching the next batch. The runner never executes instructions from GitHub or syncs statuses automatically.

A blank line or body heading ends metadata. Review evidence under Comments cannot change the assignment. Completed snapshots use verified only after independent checks. GitHub issues close with the linked evidence.
