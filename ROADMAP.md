# soda roadmap

soda is **agent-first version control for ordinary git repos.** Today it ships a
solid **foundation**; its **north star** is the four core scenarios in
[`docs/SCENARIOS.md`](./docs/SCENARIOS.md). This roadmap is the honest gap
between the two, and the build arc that closes it. Every worktree is always on
a stream; `default` is the reserved base stream, not a no-stream state, and
branches are the binding/implementation detail for that default stream.

**The foundation (shipped).** soda wraps git with four primitives git lacks:

1. **Changelists** — named, stackable, *uncommitted* groupings of the
   working-tree diff, down to **chunk** granularity. Where git has one index,
   soda has N named stages over the working tree; `submit` promotes one to a
   commit.
2. **JSON-only output** — every command emits a structured JSON envelope; there
   is no human or tagged format. Only `sd help` / `--help` is plain text.
3. **Divergence-union reconcile** — `sd pull` / `sd push` / `sd sync` reconcile
   inbound history by append-only union and disjoint-path merge, publishing with
   a fast-forward-only (CAS) push.
4. **Portable DPK packs** — pack any changelist into a self-contained `.dpk` to
   shelve, carry between machines, rewind, or replay.

**The north star (scenario 4 remaining).** The scenarios push soda past "git
overlay with changelists" into a layer that **hides git's branch model**: lines
of work become **streams**, `pull` becomes a never-failing rebase with
first-class conflicts, and `push` opens and iterates **PRs** — with no branch
nouns in the daily loop. Streams (scenario 3) and reconcile-as-rebase with a
first-class merge/conflict experience (scenario 2) are now shipped; reaching
**scenario 4 (stream → PR → iterate)** is the remaining expansion of soda's
identity, not a tweak.

Everything outside that is git's job: soda does not re-skin git's diff
renderers, grep, or cross-branch merge, and leaves old client/server ceremony outside the daily loop.
Per-line attribution is the exception agents need, so `sd annotate` exposes `git blame` as structured JSON.

Status legend (commands): ✅ shipped & tested · 🟡 partial · ❌ in-scope backlog
· 🔮 deferred · ⛔ out of scope. Scenario status: **shipped** · **partial** ·
**north star** (designed, not built).

Current implementation focus for the change bundle work:

- Committed-hash references anchor a change record to the revision that produced
  it.
- Stream preview (`--stream`) exposes the logical change as a sequential, inspectable
  stream for tooling and offline rendering.
- The full-content bundle form is the canonical inspectable representation.
- Content references are carried where a record can be represented by pointer
  rather than duplicate bytes.
- DPK round-trip progress is real: `sd pack` and `sd diff` share the same logical
  change model, but `sd apply` remains a separate execution path rather than a
  claim of general-purpose import/export support.

Run `sd schema` for the machine-readable catalog. For each git workflow mapped
to its `sd` form, see [`docs/GIT-COVERAGE.md`](./docs/GIT-COVERAGE.md).

---

## Where soda stands — honest scorecard

Measured against the four north-star scenarios:

| # | Scenario | Shipped today | Gap to close | Status |
| --- | --- | --- | --- | --- |
| 1 | **Multi-changelist editing** (chunk-level) | `sd chunk` / `sd chunks`, `sd diff` bundle, submit / pack / shelve all chunk-aware, content-anchored ownership | None material; this is the differentiator that already works end-to-end | **shipped** |
| 2 | **Reconcile under pending work** | `sd pull` / `sd push` / `sd sync` with append-only / disjoint-path union; auto-discovery; D8 lazy reconcile; **stream rebase-on-pull (fetch + advance default + rebase); pull carries uncommitted chunk-owned CLs across the rebase and materializes overlapping edits as first-class worktree conflict markers so pull never hard-aborts** | Structured (workspace) conflict storage shipped (versioned `conflicts.json`, single-level re-merge), plus the full merge experience on top: `sd merge <stream>`, branch-divergence union merge, by-ref / by-chunk `sd resolve`, the vdiff 3-pane resolver, and a `tripleHash` rerere cache | **shipped** |
| 3 | **Stream-first daily loop** | `sd stream` (list/create/switch/delete), `refs/sd/streams/*` anchoring, stream-aware `sd submit` + `sd status`, opened-files switch guard, `sd history` smartlog with per-stream commit stacks ([`STREAMS.md`](./docs/STREAMS.md)) | richer multi-stream graph art, PR status (Phase C) | **mostly shipped** |
| 4 | **Stream → PR → iterate** | Fast-forward `sd push`; divergence-union `sd pull` | Stream↔PR mapping, `gh` PR creation, auto fast-forward vs `--force-with-lease`, stacked PRs | **north star** |

**The honest read.** soda's foundation is real and tested, and scenarios 1–3
now work end-to-end: chunk-level changelists, reconcile-as-rebase with a
first-class merge/conflict experience (`sd merge`, branch-divergence union merge,
by-ref / by-chunk `sd resolve`, the vdiff 3-pane resolver, rerere), and the
stream-first daily loop with smartlog. The one north-star scenario still
unbuilt is **scenario 4 — stream → PR → iterate** (host PR creation, auto
fast-forward vs `--force-with-lease`, stacked PRs). That delta is the work below.

---

## The build arc — next steps

Three phases move soda from foundation to north star. Order reflects daily-relief
value and dependencies.

### Phase A — Streams + smartlog (Scenario 3) · highest daily relief

Detailed model: [`docs/STREAMS.md`](./docs/STREAMS.md).

- **`sd stream`** ✅ — hidden lines of work. List / create / switch without
  touching git branches. A named stream is `refs/sd/streams/<name>` with a
  detached HEAD; the reserved `default` stream is the base stream and may be
  backed by an attached branch binding. **Shipped**, plus stream-aware `sd submit`
  (advances the stream ref, base branch untouched) and an opened-files guard on
  worktree-moving switches.
  - **`sd history` = smartlog** ✅ — your streams and each stream's unpushed stack as
  a `kind`-tagged graph: a `stream` record per stream (name, current, ahead) then
  a `commit` record per commit in its stack (sha, subject, newest first).
    The old linear-history alias is gone; `sd history` is the stream-first history view
    and `sd journal` exposes the underlying journal. Richer multi-stream graph art
    and PR status are later polish.
- `sd status` stream-awareness ✅ (shows the current stream, not a raw detached
  HEAD) and `sd stream -d <name>` (delete) ✅ — shipped.
- Branch nouns leave the daily loop; explicit branches stay an interop concern
  while the daily loop stays on streams, `sd rewind`, and `sd revert`.
- **Foundational change, done:** stream tips are soda-owned refs
  (`refs/sd/streams/*`) under `.git`, a deliberate, scoped relaxation of the
  "no new git refs" rule — they never appear as branches, which is the
  branch-hiding mechanism itself.
- Cheapest visible win; unblocks Phase C.

### Phase B — Reconcile as rebase, conflicts first-class (Scenario 2) — ✅ shipped

- On a named stream, `sd pull` **rebases** the stream's commits onto the advanced
  default tip instead of refusing on detached HEAD (B-1). With a remote, it
  **fetches** and fast-forwards the local default first, then rebases onto it
  (B-2). The default-stream reconcile path is byte-identical.
- **Commit-level conflicts are data, not aborts** (B-3): a rebase conflict yields
  a `kind:"status" status:"conflicted"` record plus one `kind:"conflict"` record
  per unmerged path. The stream tip is left untouched, git is never left
  mid-rebase, and the stream's commits are preserved at `refs/sd/streams/<name>`
  so no work is lost. `sd pull` **never hard-aborts**.
- **Pull carries pending work** (B item 2): a `sd pull` that holds uncommitted,
  chunk-owned CLs no longer refuses. soda captures the pending edits, rebases on
  a clean tree, and re-applies them onto the new base with a per-file 3-way merge.
  A pending edit that overlaps the rebased base is **materialized as worktree
  conflict markers** (the jj model: the rebase succeeds, the conflict is recorded
  in the worktree and reported as `status:"conflicted"`, exit 0) rather than
  aborting or dropping the edit. The conflicted file stays a normal opened edit;
  resolving is editing the markers.
- **Conflicts are stored structurally, jj-style**: a carried conflict is recorded
  in a versioned `conflicts.json` as a logical `{ base, ours, theirs }` (each side
  base64, null when absent), lossless for every shape — edit/edit, add/add,
  delete/modify, modify/delete. Worktree markers are only a materialized view. A
  repeated `sd pull` over an unresolved conflict re-merges from the **stored**
  sides against the newer base, so it stays single-level and never nests markers.
- **First-class surface**: `sd conflicts` lists the carried conflicts (path, owning
  CL, which sides exist) as JSON; `sd resolve <file>` clears one once the file is
  reconciled (and refuses while conflict markers remain). A file whose chunks are
  split across changelists is carried once per path, and its named-CL chunk
  ownership re-binds by content signature after the rebase.
- **Surfaced in the daily loop**: `sd status` and `sd opened` emit a
  `kind:"conflict"` record per carried conflict (path plus every owning CL), and
  `sd status`'s summary carries a `conflicts` count. A conflict is visible from the
  everyday views, not only via `sd conflicts` or the worktree markers.
- **A conflict cannot silently escape unresolved**: `sd submit` refuses to commit a
  CL that holds a carried conflict, so raw `<<<<<<<` marker text can never enter git
  history. `sd pack` and `sd shelf save` refuse the same case, since serializing only the
  worktree bytes would ship a degraded marker-only artifact and drop the structured
  sides. Both gates key on the conflict record, not a text scan, name the conflicted
  files and the exact resolve-then-retry steps, and clear with `sd resolve`. This is by
  design: a conflict is resolved where it arose, never packed or shipped. soda does not
  carry an unresolved conflict across a pack because a carried conflict is a per-machine
  rebase against that machine's remote and is not meaningful to a receiver.
- **The gate is concurrency-safe**: `sd pull` writes the worktree markers and the
  `conflicts.json` record as one atomic step under the per-repo WORKSPACE lock, and the
  submit/pack/shelve gate readers take that same lock across their record read and
  their commit or archive write. A concurrent reader therefore observes the conflict
  either fully recorded (and refuses) or not yet begun (clean), never markers without
  a record. `conflicts.json` lives in the WORKSPACE lock domain so reconcile and
  `sd resolve` never race on it.

### Phase C — Stream → PR → iterate (Scenario 4)

- Workspace **stream ↔ remote-branch ↔ PR#** mapping.
- `sd push`: first push creates the remote branch and opens the PR (via `gh`);
  later pushes update the **same** PR, choosing fast-forward vs
  **`--force-with-lease`** automatically (lease keyed to the recorded remote
  position so a review push is never clobbered).
- Stacked streams → **stacked PRs** with correct bases (later).
- Depends on Phase A (streams) and Phase B (clean rebase before any force-push).

### Smaller in-scope items (independent of the arc)

| Item | Status | Notes |
| --- | --- | --- |
| `sd sync` verb overload | ✅ | Done. Bare `sd sync` means reconcile+publish only (one JSON shape) and rejects path/rev args. The old workspace-navigation surface moved onto **`sd rewind <pathspec>[@<rev>]`** for file and tree materialization; no current `sd goto` command is part of the workflow. |
| Streaming pack writer (50MB+) | ✅ | Done. `writeArchive` streams file-backed entries from disk via yazl `addFile`; the pack engine emits the worktree-content facets (whole-file adds, binary/whole-file edits) as file-backed so a large CL never materializes the new content as a full Buffer. Synthesized facets (chunk-split text edits) and the HEAD-side `orig` facet of an edit stay buffered; streaming `orig` from `git show` is a smaller follow-up. |

---

## Implemented (the foundation)

### Pillar 1 — Changelists (incl. chunks)

| Command | Status | Notes |
| --- | --- | --- |
| (no mark-for-edit verb) | ✅ | No `sd edit` / `add` / `delete`. Edit files normally; auto-discovery tracks the change into `default`. A path is "opened" exactly when it differs from HEAD. |
| `sd change [<name>] [-d <cl>]` | ✅ | Create or delete a named pending CL. The name is its identity; the description is the commit message, set at submit. |
| `sd opened [-a] [-c <cl>]` | ✅ | Opened files grouped by pending CL, with per-file chunk ownership. |
| `sd assign -c <cl> <files...>` | ✅ | Move opened files between CLs; auto-creates the target. Globs (`*.ts`, `dir/...`) match the opened set. |
| `sd chunk -c <cl> <file>:<a>-<b>` | ✅ | Assign a file's changed lines to a CL so one dirty file submits / packs / shelves across CLs. `-d` unassigns. Content-anchored; survives line shifts. |
| `sd chunks [<file>]` | ✅ | Structured read paired with `sd chunk`: every change chunk with worktree range, HEAD anchor, owning CL. See [`docs/DIFF.md`](./docs/DIFF.md). |
| `sd revert [-a] [-c <cl>] <path>` | ✅ | Byte-exact restore from `haveRev`; chunk-aware; globs match the opened set. |
| `sd diff [-c <cl>] [<path>]` | ✅ | Structured JSON output is a self-contained bundle (`meta` / `file` / `chunk`), renderable offline. See [`docs/DIFF.md`](./docs/DIFF.md). |
| `sd submit [-c <cl>] [-d <desc>]` | ✅ | Promotes a CL to a commit via a CAS HEAD advance; chunk-aware partial staging. |

### Daily loop and history

| Command | Status | Notes |
| --- | --- | --- |
| `sd status` | ✅ | Branch, upstream ahead/behind, opened files by CL. (Smartlog reframe is Phase A.) |
| `sd rewind <pathspec>[@<rev>]` | ✅ | Restore one or more paths from HEAD or a past revision; pathspecs may be files, `./...`, directories, or globs. |
| raw git branch / switch | ✅ | Branch creation and checkout remain raw-git interop when you explicitly need a branch. |
| `sd stream [<name>]` | ✅ | List streams, or create/switch (and `-d` delete) a hidden line of work. Named stream = `refs/sd/streams/<name>` + detached HEAD (never a git branch); `default` is the reserved base stream backed by a branch binding when attached. `sd status` and `sd submit` are stream-aware. See [`docs/STREAMS.md`](./docs/STREAMS.md). |
| `sd files <pattern>[@<rev>]` | ✅ | Glob `...` / `*` / `?` against `git ls-tree`; `@<rev>` lists at any revision. |
| `sd print [-q] <path>[@<rev>]` | ✅ | Path content at HEAD or any `@<rev>`. |
| `sd materialize <path> [-c <cl>]` | ✅ | Base (HEAD) and changelist-owned post-image content for one file, split-file ownership reconstructed, so a native diff editor renders both sides without reading `.sd`. |
| `sd describe <cl>` | ✅ | Resolves any git rev to its full commit sha. |
| `sd history [-m <n>]` | ✅ | Stream-first history view for submitted CLs. |
| `sd journal` | ✅ | Inspect the local event journal and recovery metadata. |
| `sd filelog [-m <n>] <path>` | ✅ | Per-path history. |
| `sd revert <pathspec|change>` | ✅ | Revert an open file or a submitted change; pathspecs target files while a change id reverses a prior change. |
| `sd label [-o] [-t <msg>] <name>` / `sd labels [<pattern>]` | ✅ | git tags. |
| `sd help [<command>]` | ✅ | |

### Pillar 3 — Divergence-union reconcile

| Command | Status | Notes |
| --- | --- | --- |
| `sd pull [-r <remote>] [-n] [-f] [--fetch-only]` | ✅ | Reconcile inbound and fast-forward the workspace; reports local commits ahead. On a named stream it fetches, advances the local default, then rebases the stream onto it, surfacing conflicted paths as data (Phase B). `--fetch-only` updates remote-tracking refs only (git fetch), leaving HEAD and the worktree untouched. |
| `sd push [-r <remote>] [-n]` | ✅ | Fast-forward publish; fails loudly when upstream advanced. (Phase C turns this into stream→PR.) |
| `sd sync [-r <remote>] [-f] [-n]` | ✅ | Pull + push with CAS. Reconcile-and-publish only; takes no path/rev args. See [`docs/AGENTIC.md`](./docs/AGENTIC.md). |
| `sd clean [-n] [-x]` | ✅ | Remove untracked files from the working tree (`git clean -fd`; `-x` adds ignored files like `git clean -fdx`). `.sd/` and `.git/` are never removed. A recovery `.dpk` is snapshotted before any deletion; run `-n` first to preview. |
| `sd rewind <pathspec>[@<rev>] [-n] [-f]` | ✅ | Restore one or more paths to HEAD or a past revision; pathspecs may be files, `./...`, directories, or globs. |

### Merge & conflict resolution

The full design is [`docs/MERGE.md`](./docs/MERGE.md). One shared engine records
every two-tip merge as a durable `MergeTransaction`; `sd submit` finalizes the
correct 2-parent commit; resolution is by ref identity and funnels through one
`applyResolution` writer.

| Command | Status | Notes |
| --- | --- | --- |
| `sd merge <stream> [-f]` / `--abort` / `--continue` | ✅ | Merge one local stream into the current one without a remote round-trip. A true overlap records structured conflicts + a `MergeTransaction`; the source stream is never moved; finalize builds a 2-parent commit. |
| `sd pull` true stream<->remote-branch divergence | ✅ | When both the stream and `origin/<remoteBranch>` diverge, `sd pull` records a union merge (instead of refusing) and binds the stream; finalize builds the 2-parent commit. |
| `sd conflicts [--chunks]` | ✅ | List carried conflicts as the `{base, ours, theirs}` triple; `--chunks` emits one content-addressed record per conflict chunk. |
| `sd resolve <file> [--accept <ref>] [--chunk <id>]` | ✅ | Clear a conflict: the reconciled worktree, a whole side by ref identity (`--accept`), or a single chunk (`--chunk`). |
| `sd vdiff` merge surface | ✅ | When a merge is in progress, vdiff renders a 3-pane (base / current / other) + result resolver with per-chunk **Accept &lt;ref&gt;** actions that funnel through `applyResolution`. |
| Resolution-as-data cache (rerere) | ✅ | A resolution is stored content-addressed by `tripleHash` (and per-chunk id), so an identical conflict on a later merge auto-applies. |
| `sd resolve --tool` (mergetool) / `sd resolve --ai` | 🔮 | Deferred. The structured `{base, ours, theirs}` sides are the contract a future external-mergetool or AI resolver will drive. |

### Pillar 4 — DPK packs

| Command | Status | Notes |
| --- | --- | --- |
| `sd pack <cl> [-o <out.dpk>]` | ✅ | DPK v6; edit / add / delete; text / binary; chunk-scoped. |
| `sd apply [-f] [-c <cl>] <file.dpk>` | ✅ | Reads v1 / 2 / 3 / 6; preflights and rolls back on mid-apply failure. |
| `sd shelf save <cl>` / `sd shelf list` / `sd shelf show <cl>` / `sd shelf delete <cl>` | ✅ | DPK archive per CL under `~/.sd/`; never touches git stash. |
| `sd shelf restore <cl> [-c <cl>]` | ✅ | Reads a shelf back into a pending CL; `stash apply` semantics (shelf retained). |

Pack/apply validation centers on soda package behavior: DPK v6 package writes, inspect/verify, and apply round trips for edit/add/delete packages. See [`docs/PACK-FORMAT.md`](./docs/PACK-FORMAT.md).

### Pillar 2 — JSON-first and introspection

| Command | Status | Notes |
| --- | --- | --- |
| `sd schema` | ✅ | Machine-readable command catalog. JSON is the only output format; there are no `--text` / `-ztag` / `-Mj` / `-G` flags. Only `--help` / usage screens are plain text. |
| `sd doctor` | ✅ | Environment / git / repo sanity checks (JSON). |
| `sd update` | ✅ | Self-update via `npm`. |
| `sd config <get\|set\|unset\|list\|path\|import>` | ✅ | Get, set, list, and import soda-owned profile and workspace settings. See [`docs/CONFIG.md`](./docs/CONFIG.md). |

### Foundational behaviors

| Behavior | Status | Notes |
| --- | --- | --- |
| Workspace storage in `<repo>/.sd/` (sibling of `.git`, git-excluded) | ✅ | Per-repo state lives in `.sd/` next to the common `.git`; soda adds `/.sd/` to `.git/info/exclude` (per-clone, not the shared `.gitignore`). Moving/renaming the repo moves its state with it. **Phase A will add soda-owned `refs/sd/streams/*`** — a deliberate, scoped relaxation of the no-new-refs rule. GC stays explicit-only. |
| Lazy reconciliation when HEAD moves outside soda (D8) | ✅ | Silent on benign fast-forwards; one-line warning on risky rewinds / divergence. |
| Auto-discovery of working-tree edits at command start | ✅ | New edits sink into `default`; existing CLs preserved. |
| CAS HEAD advance on submit | ✅ | No force-push, no overwrite of concurrent commits. |
| Cross-platform tests (Windows + Ubuntu, Node 22+) | ✅ | |

---

## Working as designed — not gaps

These look like missing features but are deliberate; do not add verbs for them.

| Topic | Decision |
| --- | --- |
| **Rename** | soda models a rename as **delete-old + add-new** everywhere (`--no-renames` in discovery, pack, undo), consistent across submit and ownership. git itself stores no rename. No `sd move` verb; threading a 5th action through types / pack / submit / diff / undo is real cost for a synthetic concept. (Optional future: *display* "renamed a→b" for a same-content add/delete pair — presentation only.) |
| **Reset / unstage** | No index tier exists — a file is opened iff it differs from HEAD. The real intent behind "unstage" (take a file out of the set I'll commit) is `sd assign -c <holding-cl>` (park), `sd revert` (drop), or `sd shelf save` (stash) — arguably better than git's single index. Ref-moving `reset --hard` stays raw git. No `sd reset` verb. |

---

## Deferred for later (🔮)

| Capability | Notes |
| --- | --- |
| DPK package edge cases | Record-format v4/v5, special filesystem types, type-change records, and normal-diff facet reconstruction remain explicit refusal paths. Keep `apply` failures clear and revisit only if real package import workflows require them. |

---

## Out of scope by design (⛔)

soda is a thin agent-first layer over git. Each row
says what to use instead.

### Cross-branch merge and integration → use git

soda's reconcile (`sd pull` / `sd sync`) handles **inbound** divergence, it
records a union merge on a true stream<->remote-branch divergence, and `sd merge
<stream>` merges one **local stream** into another without a remote round-trip.
Cross-branch *merging* of arbitrary git branches — picking and combining other
branches' history — stays git's job.

| Command | Status | Notes |
| --- | --- | --- |
| `sd integrate` / `sd integ` | ⛔ | Cross-branch merge of arbitrary git branches. Use `git merge` / `git cherry-pick`. (Local line-of-work merges are `sd merge <stream>`.) |
| `sd merge <other-git-branch>` | ⛔ | Merging an arbitrary git branch into HEAD stays raw `git merge`. (`sd merge <stream>` ✅ merges local streams.) |
| `sd interchanges` | ⛔ | Use `git log` / `git cherry`. |
| Branch / integrate adjunct records in `sd apply` | ⛔ | Refused with a clear error. |

### Diff, search, history reads → use git

| Command | Status | Notes |
| --- | --- | --- |
| `sd diff2` | ✅ | Two-revision diff ships as `sd diff --from <rev1> --to <rev2>`; there is no separate `diff2` verb. |
| `sd diff -du` / `-dn` / `-dc` / `-db` | ⛔ | SD diff-format flags, cut. `sd diff` emits one structured record. |
| `sd grep` | ⛔ | Use `git grep`. |

### Client / workspace views → use git

| Command | Status | Notes |
| --- | --- | --- |
| `sd client` / `sd clients` / `sd workspace` / `sd workspaces` | ⛔ | No depot client view. Use git worktrees / sparse-checkout, or `sd sidequest start --sparse <paths...>` for sparse local worktrees. |
| `sd flush` | ⛔ | Fake sync. No git equivalent needed. |
| `sd reconcile` | ⛔ | soda auto-discovers edits into `default`; no separate verb. |
| Client view remapping | ⛔ | The DPK `//depot/<rel>` prefix is a frozen serialization convention, not a user path model. |

### Server ceremony → not in a git wrapper

The git host owns identity, access, issues, and review.

| Command | Status | Notes |
| --- | --- | --- |
| `sd cstat` | ⛔ | Per-CL client sync state; no git-working-tree equivalent. |
| `-G` Python marshal output | ⛔ | soda is JSON-only; `-G` is not a recognized flag and is rejected as an unknown option. |
| `$EDITOR` launcher for `sd change` / `sd label` | ⛔ | Agent-first: no TTY forms. Descriptions set at `sd submit -d`; `sd label -t <msg>` inline. |
| `sd user` / `users` / `group` / `groups` | ⛔ | Local git identity + host auth. |
| `sd protect` / `protects` / `login` / `logout` / `passwd` | ⛔ | Access and auth live in the git host. |
| `sd job` / `jobs` / `jobspec` / `fix` / `fixes` | ⛔ | Use the host's issue tracker. |
| `sd review` / `reviews` | ⛔ | Use host PR review. (soda *drives* PRs in Phase C; it does not reimplement review.) |
| `sd lock` / `unlock` | ⛔ | File-level locks have no clean git equivalent. |
| `sd counter` / `counters` / `triggers` | ⛔ | Server-side counters and hooks. |
| `sd typemap` | ⛔ | soda infers text vs. binary from `git diff` heuristics. |
| `sd verify` | ⛔ | `git fsck` covers object integrity. |
| `sd obliterate` / `archive` | ⛔ | History rewrites belong in `git filter-repo`. |
| `sd export` / `replicate` | ⛔ | Server replication. |

### soda policy choices

| Capability | Status | Notes |
| --- | --- | --- |
| Workspace garbage collection (`sd gc`, `--dry-run`, `sd doctor --gc`) | ⛔ | Explicit-only by policy. soda never deletes workspace data opportunistically; pending CLs, shelves, stream tips, and workspace metadata are always preserved. |
| Byte-exact stdout matching with another CLI | ⛔ | soda is JSON-first, asserted on structural shape. DPK archives are validated by the package contract; console text is not a target. |
