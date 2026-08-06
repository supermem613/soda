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

The status bar distinguishes the cause and recovery action for sync:

- An active countdown can be double-clicked to pause automatic sync. The
  resulting `sync paused` line offers `Resume`; a normal countdown does not
  offer Resume.
- A setup, version, conflict, or blocked failure is shown as
  `sync blocked: <reason>`. Its full failure text is available on hover, and
  the line offers `Retry` rather than Resume.
- Unknown failures remain visible but do not create a silent retry loop.

A classified failure produces one Notice on the transition into the blocked
state, not one Notice for every subsequent status refresh. `Run diagnostics`
provides the full report: resolved executable, CLI version, capability verdict,
status summary, every `sd` call, and its measured duration.

## Commands and automatic scheduling

The commands are `soda-obsidian:submit-now`, `soda-obsidian:sync-now`, and
`soda-obsidian:run-diagnostics`. Settings are `sdPath`, `submitDescription`, and
`syncIntervalMinutes`. See the
[package README](../extensions/obsidian/README.md) for build and install steps.

Automatic sync defaults to every 5 minutes. Each automatic run first submits
pending default-changelist work, then syncs. Configure this cadence with
`syncIntervalMinutes`; `0` disables automatic sync. One completion-based timer
calculates the next due sync after the current run finishes. The status bar
shows one countdown to the next sync. The last successful sync timestamp
persists across Obsidian restarts, so overdue work catches up after the vault
reopens.

The plugin runs only while Obsidian is open. There is no daemon, and automation
therefore pauses while Obsidian is closed.
