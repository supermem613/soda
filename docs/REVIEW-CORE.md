# Historical renderer-neutral review core

> This file records the former TypeScript and browser review architecture. Its
> paths and browser-runtime contracts are not current. The native vdiff
> implementation and validation are documented in
> [`NATIVE-VDIFF.md`](./NATIVE-VDIFF.md).

## Renderer-neutral modules

The renderer-neutral seam has these modules:

- `src/review/records.ts` contains the discriminated record union and classifier.
- `src/review/normalize.ts` contains `normalizeVdiffRecords`, the single
  normalization pipeline.
- `src/review/providers.ts` contains `createVdiffProviders`, the provider
  contract.
- `src/review/fileIndex.ts` contains the dual-consumer file identity/index
- `src/review/fileNav.ts` contains shared file search, completeness labels, and selection stepping
  (stable ids, path+cl ordering, stats, completeness counts) used by both
  `sd tdiff` and `sd vdiff`.
- `src/review/fileTree.ts` projects the shared index into a path tree (dir rollups,
  filter-with-prune, flatten for expand/collapse) while leaves keep CL metadata.
- `src/review/liveSession.ts` owns dual-consumer Live phase state
  (`off`/`live`/`refreshing`/`stale`/`error`) and generation counters.
- `src/review/fsWatch.ts` debounces multi-root filesystem watch for runtime-owned
  Live reload (server and tdiff process), not browser-owned watchers.
- `src/review/controller.ts` owns selection, refresh generation, and prefetch
  for both renderers.
- `src/review/sessionStore.ts` owns the unified durable review-session artifact
  under `.sd/review/sessions/<id>/` (manifest, journal, runtime, logs, structure)
  shared by `sd vdiff`, `sd tdiff`, and the agent-facing `sd review` control
  plane. Launchers bind through `src/review/sessionLifecycle.ts`. UI close
  always deletes the session directory (threads included). Sessions are
  live-UI-scoped; there is no long-lived suspended review inbox. Doctor reclaim
  (`sd doctor` / `sd doctor fix`) removes crash orphans with dead pids.
- `src/review/taskJournal.ts` owns the append-only review **thread** journal used
  by `sd review inbox|note|claim|release|reply|resolve|abandon`. `sd review mcp`
  is a stdio MCP adapter over those verbs; its stdout is MCP JSON-RPC, not the
  soda envelope. Agents drain that inbox through skill `sd-review-drain`
  (`.claude/skills/sd-review-drain` and `.github/skills/sd-review-drain`).
  Copilot CLI has no `/sd drain` slash. Type `drain` so the skill loads. Each thread has
  conversation status `active|resolved|abandoned`, an ordered `messages[]`
  transcript (human and agent turns), and optional claim ownership. Queue labels
  `waiting|claimed|idle` are derived. Human `note` creates or appends; notes on
  closed threads reopen them to `active`. Claims do not auto-expire until a
  measured lease policy lands. Live vdiff posts notes through authenticated
  `POST /note` into the same journal.
- `src/review/navigate.ts` owns capability-negotiated agent navigation
  (`sd review navigate`). Live runtimes advertise `capabilities: ["navigate"]`
  (vdiff worker and tdiff process). The CLI writes `runtime/command.json`,
  returns immediately (`accepted`/`unavailable`/`failed`), and best-effort
  notifies the vdiff worker HTTP channel when a URL exists. The browser
  consumes `pendingNavigate` from `/live` and acks via `POST /navigate`.
  tdiff has no HTTP URL. It polls `runtime/command.json` on the live tick
  and acks applied or failed.

`src/vdiff/providerOperations.ts` is the single repository-bound adapter that
constructs the provider operations bag. It is not part of the renderer-neutral
core. Renderers use the same adapter instead of spelling their own operation
list.

Shared-core code must remain renderer-neutral. A shared-core module may never
import any of these renderer or lifecycle modules:

- `src/vdiff/html.ts`
- `src/vdiff/server.ts`
- `src/vdiff/window.ts`
- `src/vdiff/profile.ts`
- `src/vdiff/session.ts`

These modules contain the browser-only and process-lifecycle concerns that this
investigation excluded from sharing. The seam may provide data and providers
to renderers, but it must not take a dependency on either renderer's output
format or on the lifecycle of the process that hosts it.

The enforced import rule is stricter for the provider factory:
`src/review/providers.ts` has no relative runtime imports. Repository and command
dependencies enter through the operations adapter because importing command
data modules transitively reaches process-lifecycle state. The record module
also has no runtime imports. The normalization module may import only its two
data primitives, `src/diff/bundleStore.ts` and `src/vdiff/expandDiff.ts`.

## One normalization pipeline

Both renderers consume the normalized records returned by
`normalizeVdiffRecords`. A renderer never re-normalizes. The captured input is
normalized once at the shared seam, and the resulting records are the only
record representation passed to renderer code.

Parity is defined at the normalized-record layer: one captured input produces
one identical `NormalizedVdiffRecord[]` that both renderers consume. Parity
does not mean identical rendered bytes. Each renderer owns its own frozen
output golden, generated from that same capture. The project does not and will
not assert byte-for-byte equality between HTML output and terminal output,
because the two render different media.

## The three-command naming story

`sd diff` is JSON-only and deliberately prints no terminal diff. `sd vdiff` is
the visual browser surface. `sd tdiff` is the synchronous terminal review
surface. The natural reading of `diff` as the terminal diff is therefore wrong;
that is the specific naming confusion this work resolves with an explicit
terminal command.

`sd tdiff` accepts captured diff JSON, DPK files, the working tree, changelists,
commits, streams, and the `...` history view. Interactive terminals expose the
same seven mutation actions as `sd vdiff`. Piped and CI use remains read-only.
The deprecated, non-functional `sd vdiff --bundle` alias was removed; use
`-p`.

## Capability tiers

| Capability | Tier | Contract |
| --- | --- | --- |
| Sources | parity-now | Both renderers support captured JSON, DPK, working tree, changelist, commit, stream, and history sources. |
| Mutations | parity-now | Both renderers route the seven actions through the same mutation handler. |
| Normalized records | parity-now | Both renderers consume the same `NormalizedVdiffRecord[]`. |
| Non-interactive terminal | acceptable-degradation | `sd tdiff` prints deterministic read-only text and exposes no mutation controls. |
| Browser pane layout | browser-only | Browser resizing and persisted browser layout have no terminal equivalent. |

`ReviewController` owns provider refresh, source switching, generation tracking,
stale-load rejection, selected-record state (stable `selectedFileId` plus
index), prefetch, and action refresh for both renderers. Selection survives
refresh and mutation when the same selectable id remains present.
`selectFileId` and `createReviewSelectableIdentifier` are the dual-consumer
entry points; numeric `selectedFileIndex` stays for layout. Browser and
terminal code are views over that state.

## Placement status

The renderer-neutral modules live under `src/review/`. Browser and terminal
renderers both depend on this directory; renderer-specific code remains under
`src/vdiff/` and `src/tdiff/`.

## Large-review nav latency (gate for tree / Live)

Shared index and file-nav cost is measured before hierarchical tree or Live work:

The measurements below are historical TypeScript reference results. This
workspace does not ship that benchmark runner. Native navigation behavior is
checked by `cargo test --test review_file_navigation`; new native performance
claims require new measurements.

Committed baseline: `test/fixtures/review/file-nav-latency-baseline.json`.
CI ceilings: `test/fixtures/review/file-nav-latency-budgets.json`.

Measured on win32 / Node v24 (median of 25 iters after 5 warmup), 2000 files:

| Op | Median ms |
| --- | ---: |
| `buildReviewFileIndex` | 4.45 |
| `filterReviewFileIndex` (hit) | 0.42 |
| full j/k wrap via `stepReviewFileSelection` | 0.03 |

Finding: dual-consumer file identity and B-minus filter/step stay well under
interactive budgets through 2000 files. Tree and Live must not treat shared
index/nav as the bottleneck; measure DOM/stream/runtime cost separately when
those slices land.

## Live / watch ownership

Live reload is runtime-owned:

- `createReviewFsWatch` runs in the vdiff server (`watchRoots`, usually
  `repoRoot`) and in interactive tdiff. Debounce default is 150ms (measured for
  editor atomic-save bursts).
- `/data` returns `liveRevision` + `watching` so the browser polls a generation
  instead of owning an FS watcher.
- `createReviewLiveSession` drives explicit Live / refreshing / stale / error
  chrome for both surfaces. vdiff: Live toggle + status chip; tdiff: `L` toggle,
  `u` manual reload, status line via `formatReviewLiveStatus`.
- Refresh stays generation-safe through `ReviewController.refresh` and vdiff
  `setData({ preserveActive: true })` (selection + pane scroll).
