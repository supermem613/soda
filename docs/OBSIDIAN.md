# Soda for Obsidian

Soda for Obsidian is a thin Windows desktop client over an installed or
configured `sd` executable. It never imports Soda source or bundles Soda.

## Architecture

- `extensions/obsidian/src/sd/` is host-free. It resolves the executable,
  safely handles Windows command shims, validates JSON envelopes at
  `schemaVersion` 2, checks required capabilities, and exposes typed status,
  submit, and sync results.
- `extensions/obsidian/src/operations/` owns one serialized, coalescing
  coordinator. Every mutation passes through this funnel.
- `extensions/obsidian/src/main.ts` and `src/ui/` are the only Obsidian-facing
  layer. They own commands, settings, notices, and status rendering.

The mutation order is fixed: status, then submit, then sync. Sync runs only
after submit succeeds. A clean status is a successful no-op.

Setup, version, conflict, and blocked failures pause the affected automation
with a visible reason. An explicit Resume action clears the pause. Unknown
failures remain visible but do not create a silent retry loop.

## Commands and automatic scheduling

The commands are `soda-obsidian:submit-now`, `soda-obsidian:sync-now`, and
`soda-obsidian:run-diagnostics`. Settings are `sdPath`, `submitDescription`,
`submitIntervalMinutes`, and `syncIntervalMinutes`. See the
[package README](../extensions/obsidian/README.md) for build and install steps.

Automatic submit defaults to every 5 minutes. Automatic sync defaults to every
10 minutes. Each cadence is independent, and `0` disables that schedule. One
completion-based timer calculates the next due operation after the current run
finishes. When both operations are due, the coordinator runs status, submit,
then sync. Last-success timestamps persist across Obsidian restarts, so overdue
work catches up after the vault reopens.

The plugin runs only while Obsidian is open. There is no daemon, and automation
therefore pauses while Obsidian is closed.
