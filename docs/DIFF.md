# Diff and chunks: the visual diff (vdiff) blueprint

This document is the contract and design blueprint for a **visual diff layer**
(`vdiff`) built on top of `sd`. It specifies the two JSON reads the visualizer
consumes (`sd diff`, `sd chunks`), the one write it issues (`sd chunk`), how to
join them, and the invariants it may rely on. A visual layer should treat this
file as its API spec: `sd` is the engine, the visualizer is a renderer plus a
thin control surface over these commands.

soda is **agent-first** and **JSON-only**: every command here emits a JSON
envelope. The visualizer never parses human text and never reads
`pending.json` directly. Everything it needs is projected onto **worktree line
numbers** by these commands, so the visualizer never reimplements soda's
alignment engine. The current model uses `sd rewind` and `sd revert` for path-level rewinds and submitted-change reversions, and it also supports local snapshot recovery for captured sd operations when that mode is enabled. It does not present a general undo stack for arbitrary edits.

This document covers the multi-changelist editing workflow described in
[`SCENARIOS.md`](./SCENARIOS.md).

---

## The model in one paragraph

A file that differs from HEAD is **opened**. Its line-level changes are split
into **chunks** (maximal runs of contiguous changed lines). Each chunk is owned
by exactly one **changelist (CL)** — `default` unless explicitly assigned with
`sd chunk`. One dirty file can therefore have chunks living in several CLs at
once. `sd diff` renders the textual change; `sd chunks` reports the ownership;
`sd chunk` moves a chunk between CLs. The visualizer renders diff + ownership
together and lets the user reassign chunks.

---

## Canonical change-bundle record

The canonical machine contract for a change is a full-content change-bundle
record with explicit facets (`orig`, `changed`, optional `diff`) and the
implementation-supported metadata (`action`, `type`, `ocd`, `depotSpec`,
`baseRev`, `mappedSpec`). The `sd diff` stream is the inspectable projection of
this bundle; the DPK archive form is the transport/archival projection of the
same logical change. `sd pack`, `sd diff`, and `sd diff -s <name>` are the
shipped projections, and the round-trip is distinct from `sd apply` support.
During rollout, existing renderer compatibility remains by continuing to support
the current `kind:"file"` / `kind:"chunk"` stream as a projection over the same
canonical record.

The renderer-neutral review seam and the command naming story are documented in
[`REVIEW-CORE.md`](./REVIEW-CORE.md), the authoritative shared-core review
document.

## `sd tdiff` terminal review

```bash
sd tdiff                         # review the working tree in the terminal
sd tdiff -p diff.json   # review captured diff JSON offline
sd tdiff change.dpk              # review a portable pack offline
sd tdiff -c HEAD                 # review one commit
sd tdiff -s .              # review the current stream
sd tdiff ... -m 50               # review the working tree with selectable history
```

Interactive terminals use terminal-kit behind a pure frame renderer. `j`/`k`
navigate files; Tab and Shift+Tab move focus across Files, Original, and Modified.
Arrow keys act on the focused pane. Mouse clicks select files or focus a diff pane,
and each mouse-wheel tick scrolls one quarter of the visible viewport under the
pointer. File selection and manifest refresh render immediately; selected-file
details load in the background. Page Up/Page Down move by a viewport;
Home/End jump to the ends. `h` selects a
history source, and the action keys route assign, chunk,
revert, changelist revert, submit, and both conflict-resolution forms through
the same mutation handler used by `sd vdiff`. `q`, Escape, or Ctrl+C restores
the terminal and exits. Destructive and conflict-resolution actions require
confirmation. Exceptions, SIGINT, and SIGTERM also restore terminal state.

When stdin or stdout is not an interactive terminal, `sd tdiff` prints
deterministic sanitized text. This fallback is read-only and exposes no
mutation controls.

## `sd vdiff` live window

```bash
sd vdiff                         # open the visual diff in an app window
sd vdiff -w             # serve the live visual diff without opening an app window
sd vdiff -p diff.json   # open a captured bundle read-only
sd vdiff foo.dpk                 # render a portable pack read-only
sd vdiff [target]                # optional target selection (stream, commit-ish, or CL)
sd vdiff ...                      # open the viewer with the commit-history pane, focused on the working tree
sd vdiff ... -m 50                # list up to 50 commits in the history pane (default 25)
```

Static HTML export with `sd vdiff -o <file>` has been retired as an approved
compatibility departure from the immutable reference, not as a parity claim.
Use `sd diff` to capture JSON, then open it with `sd vdiff -p <file>` or
`sd diff | sd vdiff -i`; portable DPK inputs remain supported with
`sd vdiff <file.dpk>`. The live viewer remains supported.

`sd vdiff` accepts an optional target. `sd vdiff .` targets the current stream.
A bare target tries stream first and then a commit-ish or pending changelist.
Use `-c` to force commit-ish or pending-changelist interpretation. Examples:
`sd vdiff feature-x` (bare stream
candidate), `sd vdiff abc1234` (commit-ish target), `sd vdiff -s
feature-x` (explicit stream), and `sd vdiff -c fix-auth` (explicit changelist). A
positional target cannot be combined with `-s`, `-c`, `-i`, or
`-p`, and `-s` cannot be combined with `-c`.

A positional path ending in `.dpk` (`sd vdiff <file.dpk>`) opens a portable pack
read-only. It reconstructs the pack's change into the same two-pane surface used
for captured bundles, with no live worker, no repository binding, and no History
pane. Static HTML export is retired; DPK input continues to open in the viewer.
End-of-line-only differences (CRLF versus LF) are ignored, matching git's
`--ignore-cr-at-eol`, so a pack differing only in line endings renders as no
change. Closing the viewer window returns the terminal promptly via the
`/shutdown` endpoint instead of waiting for the ~90s idle timeout.

The `sd vdiff ...` alias opens the live viewer with a collapsible **History**
pane on the left listing submitted commits (newest first), alongside the usual
file list and diff panes, with the diff pane focused on the working tree. Each
row shows the commit index, short SHA, date, author, and description. Selecting a
commit swaps the diff pane to that commit's changes, equivalent to
`sd vdiff -c <sha>`. `-m <n>` bounds how many commits are listed (default 25).
Both side panes collapse and resize independently, and that layout persists
across launches through a small state file under `.sd/`. Plain `sd vdiff` and
path targets stay two-pane with no History pane.

By default live `sd vdiff` starts a detached worker and returns after that worker
reports readiness. The worker owns the loopback server and app-window launch, so
the terminal process does not wait for diff computation or `recordCount`. The
success record includes the server `url`, `sessionId`, `workerPid`, `logPath`,
and `sessionPath`; live mode omits `recordCount` because the browser fetches diff
data lazily from the worker.

`sd vdiff -w` uses the same detached worker and readiness contract but
does not open an app window. It is for subprocess contracts, CI, and headless
environments where the caller wants the URL and worker diagnostics without a
visible browser.

The worker keeps serving until the browser heartbeat goes idle, the authenticated
`/shutdown` endpoint is called, or the process is terminated. If the worker does
not report readiness within the bounded foreground wait, the parent returns a
failure-shaped vdiff record with session/log diagnostics and terminates the
worker process so failed launches do not leave detached servers behind.

The browser endpoint contract is loopback-only. `/healthz` is public and returns
only `{ "ok": true }`. `/`, `/data`, `/file`, `/action`, `/blame`,
`/keepalive`, `/shutdown`, and `/perf` require the URL token; `/shutdown` accepts
only `POST`. Responses do not emit CORS headers, and data-bearing responses use
`Cache-Control: no-store`.

### Continuous review stream contract

Live `sd vdiff` should preserve a continuous review stream contract. The initial
`/data` response is the manifest/stream skeleton, `/file` hydrates file bodies in
the background, the left pane stays as jump navigation, and the boot path does not
block on all file bodies. The review surface should render incrementally so the
initial viewport is available while later file bodies resolve. Captured JSON and
DPK inputs remain supported in the viewer; static HTML export is retired as an
approved compatibility departure from the immutable reference, not a parity
claim.

The review stream reserves a right-side overview lane for the native scrollbar and
the change overview rail. Scrollbar overview markers are colored by change kind
and coalesce contiguous same-kind changes into block-height markers; they are
not neutral per-row dots.

The blame gutter preserves the continuous review stream and left-pane jump
navigation: the stream skeleton remains available immediately, and blame
hydration does not replace the review surface or interrupt jump navigation. Each
hydrated file section requests and caches blame for its own file and changelist
instead of using active-file data. Committed blame rows expose human-readable
author, summary, and date while retaining commit identity for downstream
linking. For `sd vdiff -s <stream>`, blame remains lazy and uses each
hydrated file's target-side content for added and context lines and old-side
content for deleted lines. vdiff preserves the source unified diff rather than
fabricating context when old and target hunk positions cannot be reconciled
from target content. A `.dpk` source preserves the pack's own reconstructed
unified diff the same way.

When a merge is in progress, the same window also renders a 3-pane (base /
current / other) + result conflict resolver with per-chunk **Accept &lt;ref&gt;**
actions that funnel through the conflict-resolution contract in
[`CONFLICTS.md`](./CONFLICTS.md).

---

## Read 1 — `sd diff` (the change, and the bundle)

```bash
sd diff            # all opened files, grouped by CL
sd diff -c <cl>    # one pending CL (chunk-scoped), or one submitted CL's patch
sd diff -- <path>
sd diff -c <cl> -- <path>
sd diff .          # opened files under the invocation directory
sd diff src/...    # opened files under src recursively
sd diff src        # rejected: a bare directory is not a selector, use sd diff src/...
sd diff -i <a> -t <b>          # committed delta between two revisions (read-only)
sd diff -i <a> -t <b> src/...  # narrow the range diff to a pathspec
sd diff -p <file.dpk>          # diff the reconstructed contents of a portable pack (read-only)
```

For ordinary diffs and `-c` selections, `--` ends option parsing. One path
may follow it, including a name that starts with a dash. Omit the path to keep
the current mode's normal selection.

`-i <rev>` switches `sd diff` into a read-only two-revision mode: it reports
the committed delta from `<rev>` to `-t <rev>`, defaulting `-t` to `HEAD`.
This is the structured substitute for `git diff <a> <b>` and `git diff <a>..<b>`.
Each revision resolves through the same rev parser the rest of soda uses, so
branch names, tags, and `HEAD~n` all work. A trailing pathspec narrows the
range to the named files. `-i` cannot be combined with `-c`, `-s`, or
a DPK source, and `-t` requires `-i`. Because it never inspects the
working tree, the current-vs-worktree comparison stays on `sd diff -- <path>`.

The native output identifies the resolved base and tip in its meta record.
File records carry the committed old and new images and remain read-only.
Pending changes and index contents do not enter the range. Multiple selectors
can narrow the range. Exact paths, recursive `dir/...` selectors, and
wildcards follow the existing path rules. `.` and `...` resolve from the
invocation directory.

`-p <file.dpk>` reads a portable pack directly and reports the change it
carries, reconstructing each file's unified diff from the pack's original and
changed content facets. It is read-only and never touches the working tree or a
pending changelist, so it cannot be combined with `-c` or `-s`.

soda is JSON-only, so **structured `sd diff` carries the complete machine
bundle** in one read: a `kind:"meta"` base anchor, one `kind:"file"` tile per
file, and one `kind:"chunk"` record per chunk (the same ownership `sd chunks`
returns). See "The bundle" below for the full stream; this section documents the
`file` tile fields.

### Small review views

Narrow the selection first, then project the successful JSON envelope for
display. `data` is an array of kind-discriminated records. The default
full-content output stays unchanged; this review view omits chunk records and
full-image facets. It is not a preservation or apply bundle. Keep the full
bundle when reconstructing or preserving changes.

```javascript
function reviewDiff(result) {
  if (result.ok !== true) {
    throw new Error(result.error);
  }

  return {
    ...result,
    data: result.data
      .filter(
        (record) => record.kind === "meta" || record.kind === "file",
      )
      .map((record) => {
        if (record.kind === "meta") {
          return record;
        }

        const {
          kind,
          path,
          action,
          cl,
          additions,
          deletions,
          diff,
        } = record;

        return { kind, path, action, cl, additions, deletions, diff };
      }),
  };
}
```

### File tile fields (`kind:"file"`)

One `file` record per file (per CL in grouped output), carrying `kind` plus:

| Field | Type | Meaning |
| --- | --- | --- |
| `path` | string | Repo-relative POSIX path. |
| `action` | string | `edit` \| `add` \| `delete`. |
| `cl` | string | Owning changelist. Present in grouped output and native read-only automatic-file output. |
| `oldPath` | string | Pre-image path (same as `path` today; rename is delete+add). |
| `newPath` | string | Post-image path. |
| `format` | string | Always the literal `"unified"`. |
| `additions` | number | Added line count (0 for binary / pure delete). |
| `deletions` | number | Removed line count (0 for binary / pure add). |
| `diff` | string | **Chunk-only** unified text: starts at the first `@@`. Empty or `Binary files ... differ` for binary. |

The `kind` discriminator plus these nine fields are **locked** by
`test/component/diff-contract.test.ts` across edit / add / delete / binary /
multi-CL. Explicit-file output (`sd diff <file>`) for a persisted opened file
omits file-level `cl`. Its chunk records retain their actual changelist owners,
using the file's owner for chunks without an explicit assignment.

Native selected-path diff also accepts automatic Git changes shown by
`sd status`, without adding them to pending state. Those file records use
`cl: "default"` and `readOnly: true`. Plain native diff reports persisted named
owners rather than assigning every file to `default`, including Windows case
aliases and mixed-case Git paths.

Native `sd diff -c <cl>` selects an existing pending changelist before trying
the same name as a committed revision. The flag can precede or follow the path.
With `-c`, `.` selects the whole checkout, `<dir>/...` selects a subtree, and an
explicit file selects that file. Text edits are projected through the selected
changelist's chunk ownership. Their `changed.content` and patch contain only
that changelist's edits, and chunk records retain the original worktree
coordinates. Automatic files remain virtual members of `default`.

All native diff sources preserve pending state, worktree files, refs, and the
Git index. Diff does not reconcile HEAD changes or run transaction recovery.
A malformed pending sidecar is an error, not an empty ownership map.

Native `sd opened` file rows also include `cl`, consistent with their containing
changelist and the ownership reported by status and diff.

### Notes per action

- **edit** — `diff` is one or more `@@` chunks; `additions` and `deletions`
  both ≥ 1.
- **add** — `additions` ≥ 1, `deletions` = 0.
- **delete** — `additions` = 0, `deletions` ≥ 1.
- **binary** — `additions` = `deletions` = 0; `diff` announces a binary
  difference and has no `@@` chunks. Render as an opaque "binary changed" tile.
- **submitted CL** — `sd diff -c <commit-sha>` emits a canonical `meta` / `file`
  bundle. The meta anchor and file-level `cl` identify the selected commit.
  `orig.content` comes from its first parent and `changed.content` comes from
  the selected commit, not the current worktree. A root commit compares
  against an empty tree. The records are read-only and support the same path
  filters as pending changelists.

### `diff` text and worktree lines

The `diff` string is standard unified format. Each hunk header
`@@ -<a>,<b> +<c>,<d> @@` gives the **worktree** line span on the `+` side
(`<c>` start, `<d>` count). That `+` span is the same coordinate space
`sd chunks` and `sd chunk` use, so the visualizer can line diff hunks up with
chunk ownership by worktree line number.

---

## Read 2 — `sd chunks` (the ownership)

```bash
sd chunks          # every change chunk of every opened text file
sd chunks .        # opened text files under the invocation directory
sd chunks src/...  # opened text files under src recursively
```

`{ ok: true, command: "chunks", data: ChunkView[] }`, one record per chunk:

| Field | Type | Meaning |
| --- | --- | --- |
| `path` | string | Repo-relative POSIX path. |
| `index` | number | 0-based chunk position within the file, in worktree order. |
| `worktreeStart` | number | 1-based first worktree line of the chunk. |
| `worktreeLines` | number | Worktree line count. **0 for a pure deletion.** |
| `headStart` | number | 1-based first HEAD line the chunk replaces. |
| `headLines` | number | HEAD line count replaced. 0 for a pure insertion. |
| `cl` | string | Owning changelist (`default` when unassigned). |

Only **edit-on-text** files appear. Adds, deletes, and binaries are whole-file
and have no sub-file chunks — represent those at file granularity from `sd diff`
/ `sd opened`.

`worktreeStart .. worktreeStart + worktreeLines - 1` is exactly the range you
pass back to `sd chunk` (see below). For a pure deletion (`worktreeLines = 0`),
target the single line where the deletion sits: `worktreeStart-worktreeStart`.

Ownership is **content-anchored**: a chunk keeps its CL even when edits
elsewhere in the file shift its line numbers. `headStart`/`headLines` are the
stable anchor; the engine rebinds by content signature when positions drift.
`sd chunks` always reports the *current* worktree coordinates, so the
visualizer never has to track this itself.

---

## Write — `sd chunk` (reassign a chunk)

```bash
sd chunk -c <cl> <file>:<a>-<b>   # assign the chunk(s) in worktree lines a..b to <cl>
sd chunk -d <file>:<a>-<b>        # unassign those chunk(s) back to default
```

- The range selects **whole chunks**: any change chunk whose worktree lines
  intersect `a..b` is assigned in full. soda never splits a chunk, so a sloppy
  range that grazes a chunk still moves the whole chunk.
- Assigning to a named CL opens the file in that CL while leaving its other
  chunks where they were. A file can be open in `default` and several named CLs
  simultaneously.
- `-d` returns the chunk to `default` and drops the file from any named CL that
  loses its last chunk.

There is intentionally **no glob form** of `sd chunk`: a line range is
inherently per-file. It requires one concrete repo file and rejects selectors
such as `.`, `...`, `dir/...`, `*`, and `?`. The visualizer always issues one
`sd chunk` per file.

---

## The bundle (and offline use)

Structured `sd diff` is **always** the complete bundle — there is no flag. The
two reads plus the write cover the **live, local** visualizer; the bundle also
makes `sd diff` self-contained for the **offline** case: capture once, render
elsewhere. For example `ssh host 'cd repo && sd diff' > bundle.json`,
then open `bundle.json` on a machine with **no checkout and no workspace**.

Offline rendering is **read-only**: reassignment still requires the live
`sd chunk` write against the source.

### Stream shape

`{ ok: true, command: "diff", data: Record[] }`, a flat array of `kind`-tagged
records:

| `kind` | Fields | Meaning |
| --- | --- | --- |
| `meta` | `head` | The full HEAD sha the diff is against. The offline base anchor. |
| `file` | the nine fields above | One per (file, CL). add / delete / binary are whole-file tiles. |
| `chunk` | the seven `ChunkView` fields above | One per chunk of each edited text file. Absent for add / delete / binary. |

Everything the offline viewer needs is in the stream or derivable from it:

- **Per-file diffs / add-delete-binary tiles** — the `file` records (`action`,
  `format`, `diff`).
- **Chunk boundaries, worktree spans, HEAD anchors, ownership, pure-deletion
  targets** — the `chunk` records (`worktreeStart`/`worktreeLines` =
  span; `headStart`/`headLines` = anchor; `worktreeLines = 0` = pure deletion;
  `cl` = ownership).
- **Changelists and file/chunk membership, working-set overlay** — group `file`
  records by `cl` for CL membership; group `chunk` records by `path` then `cl`
  for per-chunk membership.
- **Copy-selected-range** — a `chunk`'s worktree span identifies the selection;
  the matching `file` record's `diff` holds the `+` (post-image) lines to copy.

`file` and `chunk` records both carry `cl` from the same engine, so the bundle
is internally consistent: a chunk's `cl` always matches a `file` record's `cl`
for that path. The `chunk` records are deduped to one set per file even though a
split file appears as several per-CL `file` tiles.

`sd chunks` remains available as a focused, filterable standalone read of the
same chunk model (e.g. `sd chunks <file>`); the bundle simply folds it into
`sd diff` so the common case is one call.

---

## The visualizer loop

```
1. GET  sd diff          → ONE call: meta + file tiles + chunk ownership
2. JOIN by path; align each diff @@ hunk to the chunk covering its + span
3. RENDER each chunk colored by its owning cl; show CL lanes
4. User drags chunk (path, worktreeStart..end) onto a CL lane
5. POST sd chunk -c <cl> <path>:<worktreeStart>-<end>     (or -d to unassign)
6. Re-GET sd diff (or sd chunks for just ownership) to repaint; diff text is unchanged
```

Only step 5 mutates state, and it mutates only the workspace (no git, no
workspace bytes). Steps 1, 2, 6 are pure reads. The structured `sd diff` bundle
returns the diff and the chunk ownership together, so the live loop needs a
single read; `sd chunks` is there when only ownership needs repainting.

### Joining diff to ownership

Both reads are keyed by repo-relative `path` and both speak worktree line
numbers. For a file:

- Parse each `@@ -.. +c,d @@` from `diff` → a hunk at worktree lines `c .. c+d-1`.
- For each `sd chunks` record on that file, its `worktreeStart .. +worktreeLines`
  identifies the owning CL of those lines.

Because soda emits the diff with zero context between adjacent edits, a diff
hunk and a chunk line up one-to-one in the common case. When a hunk spans
multiple chunks (different CLs), split the rendered hunk at chunk boundaries
using the `sd chunks` ranges.

---

## Invariants the visualizer may rely on

These hold by construction; build on them rather than re-deriving them.

1. **Union equals the worktree.** The union of every CL's chunks for a file
   reconstructs the working-tree bytes exactly. Nothing is dropped or
   double-counted.
2. **Each CL yields a canonical Git blob.** Chunk selection uses checkout-form
   bytes. `sd submit -c <cl>` cleans the selected bytes with native Git before
   creating the commit. `sd pack <cl>` stores blob-form facets. Display line
   endings can therefore differ from the committed blob.
3. **Chunk-only diff text.** `diff` starts at the first `@@`; no file headers to
   strip. Binary yields a non-`@@` body.
4. **Worktree coordinates everywhere.** `sd diff` (+ side), `sd chunks`, and
   `sd chunk` all use 1-based worktree line numbers. One coordinate space.
5. **Content-anchored ownership.** A chunk keeps its CL across unrelated edits
   that shift its position. If the user edits the chunk's own content so it no
   longer matches, that assignment falls back to `default`; `sd opened` surfaces
   a one-line warning. `sd chunks` will simply report the chunk as `default`.
6. **Reads never mutate.** `sd diff`, `sd chunks`, `sd opened` are side-effect
   free. Only `sd chunk` / `sd assign` / `sd revert` / `sd submit` change state.

---

## Edge cases

| Case | What the reads report | Render guidance |
| --- | --- | --- |
| Pure insertion | chunk `headLines = 0`, `worktreeLines ≥ 1` | added lines, no HEAD side |
| Pure deletion | chunk `worktreeLines = 0` at `worktreeStart` | a deletion marker between lines; target `worktreeStart-worktreeStart` to reassign |
| Adjacent edits | soda splits them into separate chunks (no context) | independently reassignable |
| Truly contiguous changed lines | one chunk (cannot be split) | one reassignable unit; this is a design floor |
| add / delete / binary file | no `sd chunks` records | whole-file tile from `sd diff` |
| Stale assignment | chunk shows `cl = default`; `sd opened` warns | repaint as default; surface the warning |

---

## Parallel development note

The visualizer is built in its own git worktree on its own branch. soda's
workspace is keyed by `sha1(realpath)` of the working directory, so a worktree at
a different path gets an isolated set of pending changelists — the two checkouts
cannot stomp each other's CLs. They share only the git object store and the
branch ref; concurrent `sd submit` is handled by soda's compare-and-swap HEAD
advance.

The only shared source files a new `vdiff` command touches are `src/cli.ts` and
the Rust command contract catalog (one entry each to register the command). Keep the renderer in
a new command file (e.g. `src/commands/vdiff.ts`) plus its own module dir so the
two worktrees never edit the same region.

---

## Command reference

| Command | Role | Output |
| --- | --- | --- |
| `sd diff [-c <cl>] [<file>...]` | change + offline visualizer data | structured JSON: flat `kind`-tagged stream (`meta`/`file`/`chunk`) |
| `sd tdiff [target]` | synchronous terminal review | interactive TUI on a terminal; deterministic read-only text when redirected |
| `sd vdiff [-p <file>\|-i]` | visual diff surface | live localhost viewer by default; captured `sd diff` JSON and DPK inputs accepted offline |
| `sd chunks [<file>]` | chunk ownership (focused) | `ChunkView[]` (7 fields) |
| `sd chunk -c <cl> <file>:<a>-<b>` | assign chunk(s) | `ChunkResult` |
| `sd chunk -d <file>:<a>-<b>` | unassign chunk(s) | `ChunkResult` |
| `sd opened [<path>] [-a] [-c <cl>]` | files by CL (+ chunk label, stale warnings); an optional path scopes to one subtree | `OpenedFile[]` |
| `sd submit -c <cl> -d <msg>` | commit one CL's blobs | submit result |

Run `sd schema` for the authoritative machine-readable catalog of every
command, flag, and output schema name.
