# Performance breakdown

soda has a universal, opt-in performance breakdown that works for **every** `sd`
command, not just `sd vdiff`. It is off by default and adds zero overhead when
disabled: the off path costs one repo-root filesystem walk plus one `existsSync`
of the toggle marker, and never spawns a git subprocess.

## Inventory-first classification

Run the inventory command before changing any interop entry. That inventory-first
rule keeps the current state visible before classification, deletion, or rewrite.

- `contract-card`: an entry that should be preserved as a contract-card item.
- `memory scenario`: an entry that should be preserved as a memory scenario.
- `smoke-ring`: an entry that should be preserved as a smoke-ring item.

No interop entry is deleted before it has been classified into one of these
destinations.

## Interop migration inventory status

The current inventory run reports:

- one contract-card file
- one memory-scenario file
- seven remaining production-routed smoke-ring entries
- `test/contracts/git/basic-contract.test.ts` is routed to the contract-card inventory entry
- `test/e2e/scenarios/sync-reconcile-memory.test.ts` is routed to the memory scenario and is no longer production routed

The inventory workflow is refreshed with:

```
npm run test:interop:inventory
```

which runs:

```
node scripts/interop-inventory.mjs --manifest test/pal-manifest.json --out test-results/interop-inventory.json
```

Run the broader exception inventory before planning the next migration slice:

```
npm run test:exception:inventory
```

That report inventories every remaining `test/interop` file plus every explicit
subprocess, backend setup, production routing, or smoke-exemption surface.
Ordinary memory-only scenarios and ordinary contract tests are intentionally not
listed unless they carry one of those exceptions.

This migration status makes no sub-60s performance claim.

## Remaining smoke-ring rationale

The migrated coverage now lives in contract cards and memory scenarios, but the interop manifest still carries a small production-routed smoke ring for behavior MemoryPal cannot model:

- `test/interop/git-interlock-dev.test.ts`: validates developer bypass and restoration of managed git hooks through real git commit hooks and sd process calls.
- `test/interop/git-interlock-doctor.test.ts`: validates doctor repair of managed git hooks and user-owned hooksPath preservation against a real git config.
- `test/interop/git-interlock.test.ts`: validates raw git commit and push blocking through actual managed git hooks after sd bootstraps a repo.
- `test/interop/journal-sink.test.ts`: validates journal-sink semantics against the real filesystem and process runtime.
- `test/interop/sd-git-submit-crash.test.ts`: validates submit crash cleanup recovery across durable commits, stale pending state, and direct pending-file rewrites.
- `test/interop/uninit.test.ts`: validates `sd uninit` cleanup of real managed hook config and workspace state.
- `test/interop/vdiff-blame.test.ts`: validates blame annotation and blame-driven diff metadata through the real git blame pipeline and vdiff rendering path.

## Turning it on

There are two ways to enable capture. Both are opt-in and neither reads
environment variables.

- Per invocation:

  ```
  sd status --perf
  ```

  Writes the report under `<repo>/.sd/perf/` (or `~/.sd/perf/` when the command
  runs outside a repo) and prints `perf report: <path>` to stderr. The report
  filename is `<timestamp>-<command>-<eventId>.json`.

- Per repo, sticky toggle. Every subsequent `sd` command in the repo captures a
  breakdown until you turn it off:

  ```
  sd dev perf on
  sd dev perf status
  sd dev perf off
  ```

  The toggle is a marker at `<repo>/.sd/dev/perf.json`. `sd dev perf` prints
  `perf: on` / `perf: off` as plain text.

## How it works

- `runCli` resolves whether capture is enabled (flag first, then the repo
  toggle), installs a perf recorder onto the command globals, and runs the whole
  command dispatch inside an `AsyncLocalStorage` scope.
- The shared runtime records the lifecycle spans `runtime:build-context` and
  `runtime:command` for every command routed through the runtime.
- The git funnel (`runGitRaw`) reads the active recorder from the scope and
  records a `git:<verb>` span for each git invocation (leading `-c key=val`
  config pairs are skipped when deriving the verb).
- `runCli` writes the JSON report after dispatch and echoes its path to stderr.
  stdout stays JSON-only, so the report never pollutes the command envelope. A
  failed report write is forensic only and never changes the command result.

## Contract-card rule for git usage

Any git usage that is part of soda's git call graph and can affect stdout or
status while also leaving durable side effects needs a contract card. Consider
refs, index, objects, worktree, remote state, conflict state, and config as the
side effects that must be accounted for.

## The report

The report is JSON. The top-level object contains:

- `schemaVersion`: currently `1`.
- `phases`: timed spans, each with `name`, `startMs`, `endMs`, `durationMs`, and
  an optional `payload`.
- `events`: instant events, each with `name` and an optional `payload`.

Span vocabulary:

- `runtime:build-context`, `runtime:command` — the command lifecycle spans,
  present for every runtime-routed command. Use these to compare end-to-end cost.
- `git:<verb>` — one span per git invocation (for example `git:fetch`,
  `git:merge-base`, `git:update-ref`). The `payload` carries `seq`, `argv`, and
  `pathCount`.
- `vdiff:*` and `server:*` — `sd vdiff` milestone and live-server route spans
  (for example `boot`, `stream`, `vdiff:get-bundle`, `vdiff:diff-result-set`,
  `vdiff:stream-preview`, `vdiff:merge-records`, `vdiff:enrich-meta`,
  `vdiff:resolve-content-references`, `vdiff:html-write`). These record into the
  same universal recorder, so `sd vdiff --perf` produces a breakdown exactly like
  any other command.

Speedify should compare the `runtime:*` spans to find end-to-end command cost,
then drill into the largest nested `git:<verb>` or `vdiff:*` span to find the
dominant work item.

## Cleanup

Every capture writes a new JSON file under `.sd/perf/`, so the directory grows
one report per `--perf` run. soda caps it:

- `sd doctor` reports how many perf reports exist and whether any are beyond the
  retention window (the newest 20 are kept).
- `sd doctor --fix` prunes the older reports, keeping the newest 20. Newest is
  decided by the leading timestamp in each report filename.

`.sd/perf/` and the `sd dev perf` toggle directory `.sd/dev/` are canonical soda
workspace state. `sd doctor` never treats them as stray directories, so a
`--fix` run cleans up old reports without deleting the directory itself. The
whole `.sd/` tree is gitignored, so perf reports never enter commits.

## Notes

- `sd vdiff` no longer has its own `--perf <file>` flag. Use the universal
  `--perf` global or the `sd dev perf` toggle instead.
- In live `sd vdiff`, the `/perf` route is token gated and only active when perf
  capture is enabled; client-side perf events are emitted only when capture is on.
