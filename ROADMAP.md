# soda roadmap

The full feature matrix for soda's `sd`-style CLI on top of git. Status
legend:

- ✅ — implemented and covered by tests.
- 🟡 — partially implemented; flag or scope gaps documented inline.
- ❌ — not yet implemented (planned or under consideration).

Run `sd schema` for the machine-readable catalog. This file is the
human-readable counterpart, including the SD surfaces soda has **not**
yet implemented.

---

## Implemented

### Opened-files surface

| Command | Status | Notes |
| --- | --- | --- |
| `sd info` | ✅ | Workspace, current change, depot root, HEAD. |
| `sd where <path>` | ✅ | Bidirectional depot ↔ workspace path mapping. |
| `sd edit [-c <cl>] <path>` | ✅ | No chmod games. `-c` targets a pending CL. |
| `sd add [-c <cl>] <path>` | ✅ | |
| `sd delete [-c <cl>] <path>` | ✅ | Deferred unlink; submit removes the file. |
| `sd opened [-a] [-c <cl>] [-p]` | ✅ | `-a` all CLs, `-p` pretty multi-CL output, `-c` filters. |
| `sd reopen -c <cl> <files...>` | ✅ | Move opened files between pending CLs. |
| `sd revert [-a] [-c <cl>] <path>` | ✅ | Byte-exact restore from recorded `haveRev`. |
| `sd diff [-c <cl>] [<path>]` | 🟡 | Opened-file diff. No-arg output groups opened files by CL. `-c` filters pending CLs or shows a submitted CL patch. Diff variants `-du`, `-dn`, `-dc` not implemented. |
| `sd submit [-c <cl>] [-d <desc>]` | ✅ | CAS HEAD advance via `git update-ref`. |

### Changelists, workspace, history

| Command | Status | Notes |
| --- | --- | --- |
| `sd sync [-f] [-n] [<rev>]` | ✅ | Supports `@<cl>`, `@<date>`, `<path>@<cl>` revspecs. `-n` previews without moving HEAD, overwriting workspace files, or requiring `-f` for opened files. |
| `sd change [-d <cl>] [-o] [-i]` | 🟡 | Form-on-stdin (`-i`), dump (`-o`), delete (`-d`). Interactive `$EDITOR` launcher not yet wired. |
| `sd fstat [-Ro] <path>` | ✅ | Text, ztag, and json output. |
| `sd files <pattern>` | ✅ | SD-style globs `...`, `*`, `?` against `git ls-tree -r HEAD`. |
| `sd have [<path>]` | ✅ | |
| `sd print [-q] <path>` | 🟡 | Always prints HEAD content. `[<rev>]` revspecs not yet wired. |
| `sd describe [-s] <cl>` | ✅ | Resolves any git rev (commit sha, branch, tag, HEAD~N) to its full commit sha. |
| `sd changes [-m <n>] [-u <user>] [-s pending\|submitted]` | ✅ | Submitted CLs are identified by their full git commit sha, read straight from `git log`. Aliased as `sd log`. |
| `sd pending` | ✅ | Lists pending CLs in this workspace. |
| `sd filelog [-m <n>] <path>` | ✅ | |
| `sd shelve [-c <cl>] [-d]` | ✅ | Plain file copies under `~/.sd/repos/<id>/shelves/`. |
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

### Integration and branching

| Command | Status | Notes |
| --- | --- | --- |
| `sd integrate` / `sd integ` | ❌ | Cross-branch merge. The git-side equivalents (`merge`, `cherry-pick`) exist but the SD-shaped surface and integration-record bookkeeping do not. |
| `sd resolve` | ❌ | Required to finish an `integrate`. |
| `sd branch` | ❌ | Branch spec editing. soda relies on git refs directly. |
| `sd merge` | ❌ | Three-way merge surface for resolve. |
| `sd diff2` | ❌ | Two-revision diff (not opened-file diff). |
| Branch / integrate adjunct records in `sd apply` | ❌ | About 0.5% of real-world DPKs include these; `apply` refuses them with a clear error today. |

### Client / workspace specification

| Command | Status | Notes |
| --- | --- | --- |
| `sd client` / `sd workspace` | ❌ | Client view editing. soda hard-codes `//depot/<rel>` ↔ `<repoRoot>/<rel>`. |
| `sd clients` / `sd workspaces` | ❌ | List clients. |
| `sd flush` | ❌ | Fake sync (rewrite `have` without touching workspace). |
| `sd reconcile` | ❌ | Distinct from soda's auto-discovery; explicit reconcile of working tree vs. depot has not been surfaced. |
| Client view remapping for non-`//depot/` prefixes | ❌ | Apply refuses non-`//depot/` records. |

### Wildcards and revspecs

| Capability | Status | Notes |
| --- | --- | --- |
| Wildcard arguments to `sd edit/add/delete/revert` (`//depot/...`, `dir/...`, `*.cpp`) | ❌ | Only literal paths today. |
| `sd print <path>@<rev>` revspecs | ❌ | Always prints HEAD. |
| `sd files //depot/...@<cl>` | ❌ | Listed against HEAD only. |
| `sd interchanges` | ❌ | List integrations between two branches. |
| `sd cstat` | ❌ | Per-CL sync state. |

### Users, groups, permissions

| Command | Status | Notes |
| --- | --- | --- |
| `sd user` / `sd users` | ❌ | No central user DB; soda uses local git identity. |
| `sd group` / `sd groups` | ❌ | |
| `sd protect` / `sd protects` | ❌ | Access controls live in the upstream git host. |
| `sd login` / `sd logout` / `sd passwd` | ❌ | Use the git host's auth (SSH agent, credential helper). |

### Jobs and review tracking

| Command | Status | Notes |
| --- | --- | --- |
| `sd job` / `sd jobs` | ❌ | Bug-tracker style work-item DB. Out of scope; use the host issue tracker. |
| `sd jobspec` | ❌ | |
| `sd fix` / `sd fixes` | ❌ | Link CLs to jobs. |
| `sd review` / `sd reviews` | ❌ | Review subscriptions. |

### Locking and admin

| Command | Status | Notes |
| --- | --- | --- |
| `sd lock` / `sd unlock` | ❌ | File-level locks have no clean git equivalent. |
| `sd counter` / `sd counters` | ❌ | Server-side counters; soda's CL counter is local-only. |
| `sd triggers` | ❌ | Server-side hooks. |
| `sd typemap` | ❌ | File-type config; soda infers text vs. binary from `git diff` heuristics. |
| `sd verify` | ❌ | Content integrity audit. |
| `sd obliterate` / `sd archive` | ❌ | History rewrites belong in `git filter-repo`, not the CLI emulator. |
| `sd export` / `sd replicate` | ❌ | Server replication. |

### Sidecar garbage collection

| Capability | Status | Notes |
| --- | --- | --- |
| `sd gc` | ❌ | Explicit sidecar mark-and-sweep for unreachable repo-local cache data under `~/.sd/`. Must preserve pending CLs, shelves, workspace metadata, and any user-owned state. |
| `sd gc --dry-run` | ❌ | Preview candidates and byte counts without deleting anything. |
| `sd doctor --gc` | ❌ | Health-check entry point that may recommend or run explicit GC. There is intentionally no opportunistic GC trigger. |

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
| Golden test corpus captured from real SD output for byte-exact stdout parity | ❌ | Tests assert structural shape, not byte-for-byte equality with a real `sd.exe`. |
