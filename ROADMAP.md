# soda roadmap

The feature matrix for soda, an agentic-first git wrapper that grafts three
Source Depot ideas — changelists, a divergence-unioning `sd pull`/`sd push`/`sd
sync`, and DPK packs — onto plain git. Status legend:

- ✅ — implemented and covered by tests.
- 🟡 — partially implemented; flag or scope gaps documented inline.
- ❌ — not yet implemented (planned or under consideration).
- ⛔ — out of scope by design; delegated to git or the git host.

Run `sd schema` for the machine-readable catalog. This file is the
human-readable counterpart, including the surfaces soda deliberately leaves
to git or the git host. For the inverse view — each git workflow mapped to its
`sd` form with a coverage status — see [`docs/GIT-COVERAGE.md`](./docs/GIT-COVERAGE.md).

---

## Implemented

### Opened-files surface

| Command | Status | Notes |
| --- | --- | --- |
| (no mark-for-edit verb) | ✅ | soda has no `sd edit` / `sd add` / `sd delete`. Edit, add, or delete files normally; auto-discovery tracks the working-tree change into the `default` changelist on the next command. Use `sd reopen -c <cl>` to group files into a named CL. |
| `sd opened [-a] [-c <cl>] [-p]` | ✅ | Groups opened files by pending CL (each CL header then its files); absorbs the old `sd pending`. `-a` all CLs, `-p` pretty multi-CL output, `-c` filters. |
| `sd reopen -c <cl> <files...>` | ✅ | Move opened files between pending CLs. |
| `sd chunk -c <cl> <file>:<a>-<b>` | ✅ | Assign a file's changed lines (a chunk) to a changelist so one dirty file submits, packs, and shelves across several CLs. `-d` unassigns back to default. Chunk ownership is anchored by content and survives line shifts. |
| `sd revert [-a] [-c <cl>] <path>` | ✅ | Byte-exact restore from recorded `haveRev`. |
| `sd diff [-c <cl>] [<path>]` | ✅ | Opened-file diff. No-arg output groups opened files by CL. `-c` filters pending CLs or shows a submitted CL patch. JSON records include repo-relative paths, unified chunk text, format, additions, and deletions for agent and visualizer use. |
| `sd submit [-c <cl>] [-d <desc>]` | ✅ | CAS HEAD advance via `git update-ref`. |

### Git daily loop

| Command | Status | Notes |
| --- | --- | --- |
| `sd status` | ✅ | Unified view: branch, upstream ahead/behind, opened files grouped by CL. |
| `sd branch [<name>] [-d <name>]` | ✅ | List, create, or delete git branches. |
| `sd switch <name> [-c]` | ✅ | Switch branches; `-c` creates the branch at HEAD first. |

### Changelists, workspace, history

| Command | Status | Notes |
| --- | --- | --- |
| `sd sync [-r <remote>] [-f] [-n] [<rev>]` | ✅ | Bare-form reconciles inbound and publishes (pull + push): fetch upstream, fast-forward when behind, union append-only / disjoint-path divergence on a fast-forward-only (CAS) push, abort unchanged on a true same-path conflict. Fast-forwards the workspace to the reconciled tip; opened files block it without `-f`. Also supports `@<cl>`, `@<date>`, `<path>@<cl>` revspec checkouts; `-n` previews. See [`docs/AGENTIC.md`](./docs/AGENTIC.md). |
| `sd pull [-r <remote>] [-n] [-f]` | ✅ | The inbound half of sync: reconcile and fast-forward the workspace without publishing. Reports local commits ahead of the upstream for `sd push` to land. |
| `sd push [-r <remote>] [-n]` | ✅ | The publish half of sync: a plain fast-forward push. Fails loudly when the upstream has advanced, telling you to run `sd pull` or `sd sync` first. |
| `sd change [<name>] [-d <cl>]` | ✅ | Create a named pending CL (`sd change <name>`) or delete one (`-d`). The CL name is its identity; the description is the commit message, set at submit. |
| `sd files <pattern>` | ✅ | Glob patterns `...`, `*`, `?` against `git ls-tree -r HEAD`. |
| `sd print [-q] <path>` | 🟡 | Always prints HEAD content. `[<rev>]` revspecs not yet wired. |
| `sd describe [-s] <cl>` | ✅ | Resolves any git rev (commit sha, branch, tag, HEAD~N) to its full commit sha. |
| `sd changes [-m <n>] [-u <user>]` | ✅ | Submitted CLs are identified by their full git commit sha, read straight from `git log`. Aliased as `sd log`. Pending CLs are shown by `sd opened`. |
| `sd filelog [-m <n>] <path>` | ✅ | |
| `sd shelve [-c <cl>] [-d]` | ✅ | DPK archive per CL under `~/.sd/repos/<id>/shelves/<cl>.dpk`. Non-destructive; same archive format as `sd pack`. Never touches git stash. |
| `sd unshelve -s <cl> [-c <cl>]` | ✅ | |
| `sd undo [-f] <cl>` | ✅ | `git revert` (no merge commit) into a new pending CL. |
| `sd label [-o] [-t <msg>] <name>` | ✅ | Maps to lightweight or annotated git tag. `-o` deletes. |
| `sd labels [<pattern>]` | ✅ | Lists tags. |
| `sd help [<command>]` | ✅ | |

### DPK pack / apply

| Command | Status | Notes |
| --- | --- | --- |
| `sd pack <cl> [-o <out.dpk>]` | ✅ | Writes DPK record-format version 6. Edit, add, delete; text, binary. |
| `sd apply [-f] [-c <cl>] <file.dpk>` | ✅ | Reads versions 1, 2, 3, and 6. Preflights all records before mutation; rolls back on mid-apply failure. `-c default` and `-c <existing-cl>` append; otherwise mints a new CL. |

Validated against 5598 real SDPack archives (100% parse rate;
edit/add/delete actions round-trip byte-for-byte). See
[`docs/PACK-FORMAT.md`](./docs/PACK-FORMAT.md) for the clean-room spec.

### Diagnostics and self-introspection

| Command | Status | Notes |
| --- | --- | --- |
| `sd doctor` | ✅ | Sanity checks on sidecar, git, repo state. |
| `sd schema [--json]` | ✅ | Machine-readable command catalog. |
| `sd update` | ✅ | Self-update via `npm`. |
| `sd --json` / `sd -ztag` / `sd -Mj` | ✅ | Global output-format flags. |

### Foundational behaviors

| Behavior | Status | Notes |
| --- | --- | --- |
| Sidecar storage under `~/.sd/` (no new git refs, no commit trailers) | ✅ | Future garbage collection is explicit-only. No startup, background, threshold, submit-time, revert-time, or opportunistic cleanup should delete sidecar data. |
| Lazy reconciliation when HEAD moves outside soda | ✅ | Silent auto-refresh on benign fast-forwards; one-line stderr warning only for risky rewinds, divergence, or unborn HEAD. Cheap fast-path read of `.git/HEAD`. |
| Auto-discovery of untracked working-tree edits at command start | ✅ | Existing CLs preserved; new edits added to default. |
| CAS-style HEAD advance on submit (no force-push, no overwrite of concurrent commits) | ✅ | |
| Per-workspace pending CL counter (`<clonePrefix>.<seq>`) | ✅ | |
| Cross-platform tests (Windows + Ubuntu, Node 22+) | ✅ | |

---

## Not yet implemented

These surfaces are not built yet but remain on the table. Sections further
below marked **out of scope** (⛔) are deliberately delegated to git or the
git host and are not planned.

### Integration and branching

| Command | Status | Notes |
| --- | --- | --- |
| `sd integrate` / `sd integ` | ❌ | Cross-branch merge. The git-side equivalents (`merge`, `cherry-pick`) exist but the SD-shaped surface and integration-record bookkeeping do not. |
| `sd resolve` (integrate conflicts) | ❌ | The three-way merge flavor that finishes an `integrate`. Distinct from the shipped `sd pull`/`sd sync` divergence reconciler (see Changelists, workspace, history above). |
| `sd merge` | ❌ | Three-way merge surface for integrate conflicts. |
| `sd diff2` | ❌ | Two-revision diff (not opened-file diff). |
| Branch / integrate adjunct records in `sd apply` | ❌ | About 0.5% of real-world DPKs include these; `apply` refuses them with a clear error today. |

### Client / workspace views ⛔

**Out of scope by design.** soda is fully git-native: it maps
`<repoRoot>/<rel>` to the working tree directly and has no configurable
Source Depot client view. Use git worktrees and sparse-checkout instead.

| Command | Status | Notes |
| --- | --- | --- |
| `sd client` / `sd workspace` | ⛔ | Client view editing; no depot client view in soda. |
| `sd clients` / `sd workspaces` | ⛔ | List clients. |
| `sd flush` | ⛔ | Fake sync (rewrite `have` without touching the workspace). |
| `sd reconcile` | 🟡 | soda auto-discovers working-tree edits into `default` at command start; an explicit reconcile verb is not separately surfaced. |
| Client view remapping | ⛔ | The DPK wire format serializes paths as `//depot/<rel>`; `apply` refuses records that do not match that convention. |

### Wildcards and revspecs

| Capability | Status | Notes |
| --- | --- | --- |
| Wildcard arguments to `sd reopen` / `sd revert` (`dir/...`, `*.cpp`) | ❌ | Only literal paths today. |
| `sd print <path>@<rev>` revspecs | ❌ | Always prints HEAD. |
| `sd files <pattern>@<cl>` | ❌ | Listed against HEAD only. |
| `sd interchanges` | ❌ | List integrations between two branches. |
| `sd cstat` | ❌ | Per-CL sync state. |

### Users, groups, permissions ⛔

**Out of scope by design.** Identity and access control are delegated to the
git host.

| Command | Status | Notes |
| --- | --- | --- |
| `sd user` / `sd users` | ⛔ | No central user DB; soda uses local git identity. |
| `sd group` / `sd groups` | ⛔ | |
| `sd protect` / `sd protects` | ⛔ | Access controls live in the upstream git host. |
| `sd login` / `sd logout` / `sd passwd` | ⛔ | Use the git host's auth (SSH agent, credential helper). |

### Jobs and review tracking ⛔

**Out of scope by design.** Use the git host's issue tracker and pull-request
review.

| Command | Status | Notes |
| --- | --- | --- |
| `sd job` / `sd jobs` | ⛔ | Bug-tracker style work-item DB; use the host issue tracker. |
| `sd jobspec` | ⛔ | |
| `sd fix` / `sd fixes` | ⛔ | Link CLs to jobs. |
| `sd review` / `sd reviews` | ⛔ | Review subscriptions. |

### Locking and admin ⛔

**Out of scope by design.** These are Source Depot server-administration
surfaces with no place in a git wrapper; the git host owns them.

| Command | Status | Notes |
| --- | --- | --- |
| `sd lock` / `sd unlock` | ⛔ | File-level locks have no clean git equivalent. |
| `sd counter` / `sd counters` | ⛔ | Server-side counters; soda's CL counter is local-only. |
| `sd triggers` | ⛔ | Server-side hooks. |
| `sd typemap` | ⛔ | File-type config; soda infers text vs. binary from `git diff` heuristics. |
| `sd verify` | ⛔ | Content integrity audit. |
| `sd obliterate` / `sd archive` | ⛔ | History rewrites belong in `git filter-repo`. |
| `sd export` / `sd replicate` | ⛔ | Server replication. |

### Sidecar garbage collection ⛔

**Out of scope by design (explicit-only).** soda never deletes sidecar data
opportunistically. If a GC verb is ever added it must be explicit and must
preserve pending CLs, shelves, and workspace metadata.

| Capability | Status | Notes |
| --- | --- | --- |
| `sd gc` | ⛔ | Explicit sidecar mark-and-sweep for unreachable repo-local cache data under `~/.sd/`. |
| `sd gc --dry-run` | ⛔ | Preview candidates and byte counts without deleting anything. |
| `sd doctor --gc` | ⛔ | Health-check entry point that may recommend explicit GC. No opportunistic trigger. |

### Diff and search variants

| Capability | Status | Notes |
| --- | --- | --- |
| `sd grep` | ❌ | Use `git grep` directly. |
| `sd annotate` | ❌ | Use `git blame` directly. |
| `sd diff -du` / `-dn` / `-dc` / `-db` | ❌ | Only the default diff format is wired. |

### Output formats

| Capability | Status | Notes |
| --- | --- | --- |
| `-G` Python marshal output | ❌ | Recognized for compatibility but currently emits a clear error; the SD-protocol Python marshal encoder is not implemented. |

### DPK format edges

| Capability | Status | Notes |
| --- | --- | --- |
| DPK record-format versions 4 and 5 on read | ❌ | Refused with a clear error. |
| `apple` / `symlink` / `unicode` file types | ❌ | Refused on apply; not emitted on pack. |
| Apple resource fork side files (legacy version-3 layout) | ❌ | |
| RCS keyword expansion (`ktext`, `kxtext`, `text+r`) | ❌ | Bytes pass through verbatim today. |
| Type-change records (edit where post-type differs from pre-type) | ❌ | |
| Shelve / unshelve pack variants | ❌ | |
| Normal-diff (`o_d`, `_cd`) facet reconstruction on apply | ❌ | soda always emits a full `changed` facet so its own packs never require this. |

### Other candidates

| Capability | Status | Notes |
| --- | --- | --- |
| Interactive `$EDITOR` launcher for `sd change` and `sd label` | ❌ | Form-on-stdin / dump-to-stdout only. |
| Streaming pack writer for very large CLs (50MB+) | ❌ | In-memory buffering today. |
| Byte-exact stdout parity with a real `sd.exe` | ⛔ | Out of scope. soda is a git wrapper, not an emulator; output is JSON-first and asserted on structural shape. DPK archives stay byte-compatible (see DPK pack / apply); console text does not. |
