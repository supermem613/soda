# Renderer-neutral review core

This document is the authoritative home of the naming story and of the
shared-core review rules. Later work updates this section rather than creating
a second account elsewhere.

## Renderer-neutral modules

The renderer-neutral seam has three modules:

- `src/vdiff/records.ts` contains the discriminated record union and classifier.
- `src/vdiff/normalize.ts` contains `normalizeVdiffRecords`, the single
  normalization pipeline.
- `src/vdiff/providers.ts` contains `createVdiffProviders`, the provider
  contract.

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
`src/vdiff/providers.ts` has no relative runtime imports. Repository and command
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
the visual browser surface. The future `sd tdiff` command will be the
synchronous terminal review surface. The natural reading of `diff` as the
terminal diff is therefore wrong today; that is the specific naming confusion
this investigation surfaced.

The current campaign slice is `shared-core-seam`. `sd tdiff` does not exist
yet. The ordered slices that follow are `frame-buffer-and-terminal-safety`,
`tdiff-offline-slice`, `tdiff-live-sources`, `tdiff-interactive-actions`,
`tdiff-ship-public-surface`, `review-controller-lift`, and `vdiff-thin-view`.
The separate `bundle-flag-bug` slice remains deferred. These slices can add the
terminal renderer, command surface, and later shared controller without
changing the naming story above.

## Placement status

For this behaviour-preserving slice, the renderer-neutral modules live under
`src/vdiff/`. That placement is a preparer proposal pending owner confirmation.
Before the next slice, the owner will decide whether to relocate the modules
to a neutral directory.
