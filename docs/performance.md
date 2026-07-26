# Performance breakdown

soda has a universal, opt-in performance breakdown that works for **every** `sd`
command, not just `sd vdiff`. It is off by default and adds zero overhead when
disabled: the off path costs one repo-root filesystem walk plus one `existsSync`
of the toggle marker, and never spawns a git subprocess.

Large-repo sidequests can be started sparsely to avoid materializing the full worktree; that lowers checkout cost. Full sidequest checkouts still use capped parallel checkout config so checkout work stays bounded.

## Coverage classification

Run the ordinary contract and component suites before changing any coverage entry. That
classification rule keeps the current coverage location visible before moving a
case to a contract card, a MemoryPal scenario, or an explicit subprocess
contract.

- `contract-card`: coverage that should live as a contract card.
- `memory scenario`: coverage that should stay as a MemoryPal scenario.
- `subprocess contract`: coverage that should remain in an explicit subprocess
  contract.

No case is moved before it has been classified into one of these destinations.

## Coverage status

The current coverage model lives in contract cards and MemoryPal scenarios, with
explicit subprocess contracts for the cases that still need a real subprocess.
Contract cards should prove the git input and output of specific commands in
specific circumstances, not reenact full user workflows. Ordinary MemoryPal
tests stay in-process; platform-specific cases remain explicit.

This coverage split makes no sub-60s performance claim.

## Explicit subprocess rationale

The active coverage model keeps the default path in contract cards and MemoryPal
scenarios, while only the platform-specific subprocess cases get dedicated
subprocess contracts.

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
- Live `sd vdiff` records foreground startup separately from worker-owned server
  and browser activity. The foreground process returns after worker readiness;
  the worker continues to own `/data`, `/file`, `/action`, `/blame`, `/keepalive`,
  `/shutdown`, and `/perf` until heartbeat idle close or authenticated shutdown.

Speedify should compare the `runtime:*` spans to find end-to-end command cost,
then drill into the largest nested `git:<verb>` or `vdiff:*` span to find the
dominant work item.

## `sd vdiff` no-harm measurements

Use the universal perf capture path when validating `sd vdiff` stream work:

- `sd vdiff --perf`
- `sd vdiff --no-window --perf`
- or `sd dev perf on` / `sd dev perf off` for sticky repo-local capture

The no-harm expectation is that stream rendering does not regress boot. The
initial view should remain available without waiting for every file body to load,
and the `/data` + `/file` stream path should stay incremental at startup.

## Large sidequest checkouts

`sd sidequest start --sparse <paths...>` is the large-repo path when an agent only
needs a slice of the tree. It creates the sidequest worktree without checking out
every tracked file, initializes cone-mode sparse-checkout, then materializes only
the requested tracked paths. That keeps object storage shared with the origin
while avoiding the working-tree cost of files outside the sparse cone.

Full sidequest starts still use `git worktree add`, but soda passes capped
parallel checkout config for large tracked-file counts so normal checkouts can
use worker threads without oversubscribing the machine.

## Large blob reads

The synchronous git path captures child stdout in a spawnSync buffer capped at
256MiB, so it is not suitable for bulk blob reads. A single `git cat-file --batch`
request emits every requested blob concatenated on stdout, which can exceed the
synchronous buffer even when the individual blobs are small. Bulk blob reads
therefore run on the async streaming git path in size-budget batches so no
single batch exceeds the cap. The submit-side reader `readBlobsAtBatch` in
`src/git/plumbing.ts` and the tree-level merge reader `catBlobsBatch` in
`src/git/plumbing.ts` follow that contract; a blob larger than the budget still
reads in its own batch rather than being skipped.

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
