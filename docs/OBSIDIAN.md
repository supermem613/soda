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
after submit succeeds. A clean status is a successful no-op. Observe-only mode
still reads status but only reports the submit and sync actions it would take.

Setup, version, conflict, and blocked failures pause the affected automation
with a visible reason. An explicit Resume action clears the pause. Unknown
failures remain visible but do not create a silent retry loop.

## Manual product surface

The commands are `soda-obsidian:submit-now`, `soda-obsidian:sync-now`, and
`soda-obsidian:run-diagnostics`. Settings are `sdPath`, `submitDescription`,
and `observeOnly`. See the
[package README](../extensions/obsidian/README.md) for build and install steps.

Automatic scheduling is not included in the current manual-only feature set.
The proposed 5-minute submit and 10-minute sync cadences are unmeasured
hypotheses, not defaults. Diagnostics records real call durations so later work
can use measured vault data instead of guessed intervals.

The plugin runs only while Obsidian is open. There is no daemon, and automation
therefore pauses while Obsidian is closed.
