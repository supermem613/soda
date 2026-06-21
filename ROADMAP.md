# soda roadmap

soda is **agent-first version control for ordinary git repos.** It wraps git so
an agent (or a person) can run the whole day-to-day loop through one JSON-first
CLI, dropping to raw `git` only for the rare advanced operation. soda adds
exactly four things git lacks, and stops there:

1. **Changelists** — named, stackable, *uncommitted* groupings of the
   working-tree diff, down to chunk granularity. Where git has one index, soda
   has N named stages layered over the working tree. `submit` promotes one CL to
   a commit.
2. **JSON-first output** — every command emits a structured record by default,
   so agents and tools parse instead of scrape. `--text` / `-ztag` are opt-in.
3. **Divergence-union sync** — `sd pull` / `sd push` / `sd sync` reconcile
   inbound history by append-only union and disjoint-path merge, then publish
   with a fast-forward-only (CAS) push.
4. **Portable DPK packs** — pack any changelist into a self-contained `.dpk` to
   shelve it, carry it between machines, rewind, or replay.

Everything else is git's job. soda does not re-skin git's diff renderers,
blame, grep, or merge, and it carries none of the Source Depot client/server
ceremony it was originally cloned from. Where git already does a job well, soda
delegates rather than wrapping.

The **core scenarios** these pillars exist to serve — multi-changelist editing,
reconcile under pending work, the branchless daily loop, and stream → PR
iteration — are enshrined in [`docs/SCENARIOS.md`](./docs/SCENARIOS.md). That
document is the north star: every command and change is measured against it.

Status legend:

- ✅ — implemented and covered by tests.
- 🟡 — partially implemented; the gap is noted inline.
- ❌ — in-scope backlog; advances one of the four pillars but is not built yet.
- 🔮 — deferred for later; real work parked until a concrete need appears.
- ⛔ — out of scope by design; use git directly, or a Source Depot surface
  deliberately cut.

Run `sd schema` for the machine-readable command catalog. This file is the
human-readable counterpart. For the inverse view — each git workflow you already
know, mapped to its `sd` form — see [`docs/GIT-COVERAGE.md`](./docs/GIT-COVERAGE.md).

---

## Implemented

### Pillar 1 — Changelists

| Command | Status | Notes |
| --- | --- | --- |
| (no mark-for-edit verb) | ✅ | soda has no `sd edit` / `sd add` / `sd delete`. Edit, add, or delete files normally; auto-discovery tracks the working-tree change into the `default` changelist on the next command. A path is "opened" exactly when it differs from HEAD. |
| `sd change [<name>] [-d <cl>]` | ✅ | Create a named pending CL (`sd change <name>`) or delete one (`-d`). The CL name is its identity; its description is the commit message, set at submit. |
| `sd opened [-a] [-c <cl>] [-p]` | ✅ | Opened files grouped by pending CL (each CL header then its files), with per-file chunk ownership. `-a` all CLs, `-p` pretty multi-CL output, `-c` filters. |
| `sd reopen -c <cl> <files...>` | ✅ | Move opened files between pending CLs; auto-creates the target CL. Path args accept globs (`*.ts`, `dir/...`, `?`) matched against the opened-file set. |
| `sd chunk -c <cl> <file>:<a>-<b>` | ✅ | Assign a file's changed lines (a chunk) to a CL, so one dirty file can submit, pack, and shelve across several CLs. `-d` unassigns back to default. Chunk ownership is anchored by content and survives line shifts across HEADs. |
| `sd chunks [<file>]` | ✅ | Structured read that pairs with `sd chunk`: lists every change chunk of opened text files with its worktree range, HEAD anchor, and owning CL. JSON-first; the worktree range feeds straight back into `sd chunk`. Powers visual/agent chunk reassignment. |
| `sd revert [-a] [-c <cl>] <path>` | ✅ | Byte-exact restore from recorded `haveRev`; chunk-aware (`-c` reverts only that CL's chunks). Path args accept globs matched against the opened-file set (scoped to `-c` when present). |
| `sd diff [-c <cl>] [<path>]` | ✅ | Opened-file diff. No-arg output groups opened files by CL. `-c` filters pending CLs (chunk-scoped) or shows a submitted CL patch. Structured (`--json`) output is a self-contained bundle (a `meta` head anchor, per-file `file` tiles, per-chunk `chunk` ownership) renderable offline without a checkout or sidecar; `--text` is the lean patch. See [`docs/DIFF.md`](./docs/DIFF.md). |
| `sd submit [-c <cl>] [-d <desc>]` | ✅ | Promotes a CL to a commit via a CAS HEAD advance (`git update-ref`); chunk-aware partial-file staging. |

### Git daily loop

| Command | Status | Notes |
| --- | --- | --- |
| `sd status` | ✅ | Unified view: branch, upstream ahead/behind, opened files grouped by CL. |
| `sd branch [<name>] [-d <name>]` | ✅ | List, create, or delete git branches. |
| `sd switch <name> [-c]` | ✅ | Switch branches; `-c` creates the branch at HEAD first. |
| `sd files <pattern>[@<rev>]` | ✅ | Glob patterns `...`, `*`, `?` against `git ls-tree -r`. A `@<rev>` revspec (sha, branch, tag, `HEAD~N`, or `YYYY/MM/DD` date) lists the tree at that revision instead of HEAD. |
| `sd print [-q] <path>[@<rev>]` | ✅ | Prints a path's content. `@<rev>` reads it at any git revision (sha, branch, tag, `HEAD~N`, or `YYYY/MM/DD` date); bare form reads HEAD. |
| `sd describe [-s] <cl>` | ✅ | Resolves any git rev (commit sha, branch, tag, HEAD~N) to its full commit sha. |
| `sd changes [-m <n>] [-u <user>]` | ✅ | Submitted CLs are git commits, read straight from `git log`. Aliased as `sd log`. Pending CLs are shown by `sd opened`. |
| `sd filelog [-m <n>] <path>` | ✅ | Per-path history from `git log`. |
| `sd undo [-f] <cl>` | ✅ | `git revert` (no merge commit) into a new pending CL. |
| `sd label [-o] [-t <msg>] <name>` | ✅ | Lightweight or annotated (`-t`) git tag; `-o` deletes. |
| `sd labels [<pattern>]` | ✅ | Lists tags. |
| `sd help [<command>]` | ✅ | |

### Pillar 3 — Divergence-union sync

| Command | Status | Notes |
| --- | --- | --- |
| `sd sync [-r <remote>] [-f] [-n] [<rev>]` | ✅ | Bare form reconciles inbound and publishes (pull + push): fetch upstream, fast-forward when behind, append-only / disjoint-path union on a fast-forward-only (CAS) push, abort unchanged on a true same-path conflict. Fast-forwards the workspace to the reconciled tip; opened files block it without `-f`. Also supports `@<cl>`, `@<date>`, `<path>@<cl>` revspec checkouts; `-n` previews. See [`docs/AGENTIC.md`](./docs/AGENTIC.md). |
| `sd pull [-r <remote>] [-n] [-f]` | ✅ | The inbound half: reconcile and fast-forward the workspace without publishing. Reports local commits ahead of the upstream for `sd push` to land. |
| `sd push [-r <remote>] [-n]` | ✅ | The publish half: a fast-forward push. Fails loudly when the upstream has advanced, telling you to run `sd pull` or `sd sync` first. |

### Pillar 4 — DPK packs

| Command | Status | Notes |
| --- | --- | --- |
| `sd pack <cl> [-o <out.dpk>]` | ✅ | Writes DPK record-format version 6. Edit, add, delete; text, binary. Chunk-scoped: packs the CL's effective per-file bytes. |
| `sd apply [-f] [-c <cl>] <file.dpk>` | ✅ | Reads versions 1, 2, 3, and 6. Preflights all records before mutation; rolls back on mid-apply failure. `-c default` and `-c <existing-cl>` append; otherwise mints a new CL. |
| `sd shelve [-c <cl>] [-d]` | ✅ | DPK archive per CL under `~/.sd/repos/<id>/shelves/<cl>.dpk`. Non-destructive; same format as `sd pack`. Never touches git stash. |
| `sd unshelve -s <cl> [-c <cl>]` | ✅ | Reads the shelf DPK back into a pending CL; keeps the three-way overwrite guard; two-pass (validate all, then apply). The shelf is retained (it is `stash apply`, not `pop`). |

Pack/apply is validated against 5598 real SDPack archives (100% parse rate;
edit/add/delete actions round-trip byte-for-byte). See
[`docs/PACK-FORMAT.md`](./docs/PACK-FORMAT.md) for the clean-room spec.

### Pillar 2 — JSON-first output and introspection

| Command | Status | Notes |
| --- | --- | --- |
| `sd --json` / `sd -ztag` / `sd -Mj` | ✅ | Global output-format flags. JSON is the default; text/ztag are opt-in. |
| `sd schema [--json]` | ✅ | Machine-readable command catalog. |
| `sd doctor` | ✅ | Sanity checks on sidecar, git, and repo state. |
| `sd update` | ✅ | Self-update via `npm`. |

### Foundational behaviors

| Behavior | Status | Notes |
| --- | --- | --- |
| Sidecar storage under `~/.sd/` (no new git refs, no commit trailers) | ✅ | Garbage collection is explicit-only. No startup, background, threshold, submit-time, revert-time, or opportunistic cleanup ever deletes sidecar data. |
| Lazy reconciliation when HEAD moves outside soda | ✅ | Silent auto-refresh on benign fast-forwards; a one-line stderr warning only for risky rewinds, divergence, or unborn HEAD. Cheap fast-path read of `.git/HEAD`. |
| Auto-discovery of working-tree edits at command start | ✅ | Existing CLs preserved; new edits sink into `default`. |
| CAS-style HEAD advance on submit | ✅ | No force-push, no overwrite of concurrent commits. |
| Per-workspace pending CL counter (`<clonePrefix>.<seq>`) | ✅ | |
| Cross-platform tests (Windows + Ubuntu, Node 22+) | ✅ | |

---

## In-scope backlog (❌)

Planned work that deepens one of the four pillars. Anything git already does
well lives under **Out of scope** below, not here.

### Changelist and workspace ergonomics

Wildcard path args (`sd reopen` / `sd revert`) and revspec reads (`sd print
<path>@<rev>`, `sd files <pattern>@<rev>`) shipped; see Implemented above.
`sd chunk` stays single-file by design: its line range is inherently per-file,
so a glob across many files with one shared range would be a footgun.

| Capability | Status | Notes |
| --- | --- | --- |
| Streaming pack writer for very large CLs (50MB+) | ❌ | In-memory buffering today. The only open pillar-4 item; matters once an agent packs a CL larger than comfortable memory. |

---

## Deferred for later (🔮)

Real work, but parked until a concrete need appears. Not active backlog.

| Capability | Notes |
| --- | --- |
| DPK read of legacy SD pack variants | Record-format versions 4 and 5; `apple` / `symlink` / `unicode` file types; Apple resource-fork side files (legacy v3 layout); RCS keyword expansion (`ktext`, `kxtext`, `text+r`); type-change records; normal-diff (`o_d`, `_cd`) facet reconstruction. These are interop edges for *consuming* real Source Depot archives; soda's own packs are version 6 and round-trip byte-exact without them (~0.5% of real-world DPKs hit these). `apply` refuses each with a clear error today. Revisit only if importing legacy SDPack archives becomes a real workflow. |

---

## Out of scope by design (⛔)

soda is a thin agent-first layer over git, not a Source Depot emulator. The
surfaces below are deliberately not built. Each row says what to use instead.

### Merge and integration → use git

soda's `sd pull` / `sd sync` reconciler handles inbound divergence (append-only
union / disjoint paths). Everything beyond that — branching merges, cherry-picks,
conflict resolution — is raw git.

| Command | Status | Notes |
| --- | --- | --- |
| `sd integrate` / `sd integ` | ⛔ | Cross-branch merge. Use `git merge` / `git cherry-pick`. |
| `sd resolve` (integrate conflicts) | ⛔ | Three-way merge resolution. Use `git merge` + `git mergetool`. Distinct from the shipped `sd pull`/`sd sync` divergence reconciler. |
| `sd merge` | ⛔ | Use `git merge`. |
| `sd interchanges` | ⛔ | List integrations between two branches. Use `git log` / `git cherry`. |
| Branch / integrate adjunct records in `sd apply` | ⛔ | Tied to the integration model above; `apply` refuses them with a clear error and will continue to. |

### Diff, search, and history reads → use git

git's own diff/search/blame beat any SD-shaped re-skin, and the JSON `sd diff`
record already serves agents structurally.

| Command | Status | Notes |
| --- | --- | --- |
| `sd diff2` | ⛔ | Two-revision diff. Use `git diff <rev1> <rev2>`. |
| `sd diff -du` / `-dn` / `-dc` / `-db` | ⛔ | SD diff-format flags, deliberately cut. `sd diff` emits one structured JSON record; rendering variants are git's job. |
| `sd grep` | ⛔ | Use `git grep`. |
| `sd annotate` | ⛔ | Use `git blame`. |

### Client / workspace views → use git

soda is fully git-native: it maps `<repoRoot>/<rel>` to the working tree
directly and has no configurable Source Depot client view.

| Command | Status | Notes |
| --- | --- | --- |
| `sd client` / `sd clients` / `sd workspace` / `sd workspaces` | ⛔ | No depot client view. Use git worktrees and sparse-checkout. |
| `sd flush` | ⛔ | Fake sync (rewrite `have` without touching the workspace). No git equivalent needed. |
| `sd reconcile` | ⛔ | soda auto-discovers working-tree edits into `default` at command start; no separate verb. |
| Client view remapping | ⛔ | The DPK wire format serializes paths as `//depot/<rel>`; that prefix is a frozen serialization convention, not a user-facing path model. |

### Source Depot server ceremony → not in a git wrapper

Client/server protocol artifacts and server-administration surfaces with no
place in a git overlay. The git host owns identity, access, issues, and review.

| Command | Status | Notes |
| --- | --- | --- |
| `sd cstat` | ⛔ | Per-CL client sync state; no equivalent in a git working tree. |
| `-G` Python marshal output | ⛔ | SD-protocol marshal encoder. soda is JSON-first; the format is recognized only to emit a clear error. |
| Interactive `$EDITOR` launcher for `sd change` / `sd label` | ⛔ | Agent-first: no TTY forms. A CL's description is set at `sd submit -d`; `sd label -t <msg>` takes the message inline. |
| `sd user` / `sd users` / `sd group` / `sd groups` | ⛔ | No central identity DB; soda uses local git identity and the host's auth. |
| `sd protect` / `sd protects` / `sd login` / `sd logout` / `sd passwd` | ⛔ | Access control and auth live in the git host (SSH agent, credential helper). |
| `sd job` / `sd jobs` / `sd jobspec` / `sd fix` / `sd fixes` | ⛔ | Work-item tracking. Use the host's issue tracker. |
| `sd review` / `sd reviews` | ⛔ | Review subscriptions. Use host pull-request review. |
| `sd lock` / `sd unlock` | ⛔ | File-level locks have no clean git equivalent. |
| `sd counter` / `sd counters` / `sd triggers` | ⛔ | Server-side counters and hooks. |
| `sd typemap` | ⛔ | File-type config; soda infers text vs. binary from `git diff` heuristics. |
| `sd verify` | ⛔ | Content-integrity audit; git object integrity covers it (`git fsck`). |
| `sd obliterate` / `sd archive` | ⛔ | History rewrites belong in `git filter-repo`. |
| `sd export` / `sd replicate` | ⛔ | Server replication. |

### soda policy choices

| Capability | Status | Notes |
| --- | --- | --- |
| Sidecar garbage collection (`sd gc`, `sd gc --dry-run`, `sd doctor --gc`) | ⛔ | Explicit-only by policy. soda never deletes sidecar data opportunistically. If a GC verb is ever added it must be explicit and must preserve pending CLs, shelves, and workspace metadata. |
| Byte-exact stdout parity with a real `sd.exe` | ⛔ | soda is a git wrapper, not an emulator; output is JSON-first and asserted on structural shape. DPK archives stay byte-compatible (see Pillar 4); console text does not. |
