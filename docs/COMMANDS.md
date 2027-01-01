# Command reference

`sd` is the single CLI executable for Soda. Every command emits a structured JSON envelope on stdout (`{ ok, command, data }` on success, `{ ok, command, error, hint }` on failure). The only plain-text surfaces are `sd help`, explicit `-h` screens, and `sd -V`.

`sd schema` is the authoritative machine-readable catalog of every command, flag, argument, and output shape. `sd help <command>` prints the full per-command help text.

## Path-selector families

All multi-file path selectors resolve relative to the current working directory (`cwd`) and follow one shared syntax:

| Selector | Meaning | Example |
| --- | --- | --- |
| `dir/...` or `./dir/...` | Recursive: all matching files under `dir/` including subdirectories | `sd assign -c feat ./src/...` |
| `dir/*` or `./dir/*` | Single directory: direct children of `dir/` only (does not descend into subdirectories) | `sd assign -c feat ./src/*` |
| `.` or `...` | Recursive under the current working directory (`cwd`) | `sd diff .` |
| `*.ext`, `?`, `dir/.../*.rs` | `*` matches within one path segment (`[^/]*`); `?` matches one character; `.../` matches zero or more directories | `sd revert ./src/*.ts` |
| `dir` or `dir/` (bare directory) | Rejected by opened-file commands (use `dir/...` or `dir/*`); accepted recursively by `sd opened` and tracked-file commands | `sd opened src/` |

Path arguments belong to three command-specific families:

- **Opened-file selectors** (`sd assign`, `sd diff`, `sd chunks`, `sd revert`): resolve `.`, `...`, `dir/...`, `dir/*`, `*`, and `?` against opened files under `cwd`. Bare directories are rejected with a `dir/...` hint so recursive mutations are always explicit. `sd opened [path]` accepts the same selectors plus bare directories (`sd opened src/`, `sd opened ./src/*`, `sd opened ./src/...`).
- **Tracked-file selectors** (`sd files`, `sd print`, `sd filelog`, `sd remove`, `sd rewind`): resolve the same selectors (plus bare directories) against tracked files in Git.
- **Single-file paths** (`sd chunk`, `sd resolve`, `sd materialize`, `sd annotate`): require one concrete repository file and reject multi-file selectors with guidance.

## Setup and adoption

These commands create or remove the `.sd/` workspace through the shared `initialize_or_adopt` path. Every other repo-scoped command requires an adopted repository and fails loudly until adoption runs. The sole read-only exception is `sd status`, which returns a Git-only snapshot with `"initialized": false` on an unadopted repository without writing anything.

| Command | Summary |
| --- | --- |
| `sd init` | Adopt a directory or existing Git repository and create `.sd/`. |
| `sd clone [-b <branch>] [-m <count>] <remote> [dir]` | Clone a remote repository and adopt it in one step. Omitting `dir` derives the target folder name from the remote URL. |
| `sd connect <remote> [path]` | Connect an existing repository to a local or bare remote and adopt it. |
| `sd uninit` | Remove managed Git interlock hooks and the repo `.sd/` workspace, restoring the prior `core.hooksPath` when valid. |

## Status, history, and inspection

Read-only commands never mutate workspace state.

| Command | Summary |
| --- | --- |
| `sd status` | Fast local snapshot of the current stream, branch, remote bind, changelists, opened counts, conflicts, shelves, and divergence. |
| `sd opened [path]` | List opened files grouped by pending changelist; optionally filter by directory or selector (`src/`, `src/...`, `src/*`, `.`). |
| `sd chunks [paths...]` | List per-chunk ownership for opened text files. |
| `sd diff [paths...]` | Emit a structured, lossless change bundle for opened files, revision ranges (`-r` / `-t`), or a stream (`-s <name>`). |
| `sd tdiff` | Review a diff synchronously in the terminal. |
| `sd vdiff` | Open the working diff and history in the native Windows visual diff viewer. |
| `sd history [options] [paths...]` | Show stream history and bounded submitted commits. `-u` inspects the live push destination, even with `-b`, and returns `pushEndpointId` for `-E`. `-u -t` reports `destinationExists` and uses the destination tip if present. Otherwise it excludes commits reachable from all advertised branch heads. `-u -x` requires an absent branch. Offline `-r` and `-l` return a null ID. `-l` refuses a tracking ref from a different fetch URL. `-T/-0` read literal filters. Renames match either name before `-m` limits the result. |
| `sd describe <rev...>` | Describe one or more submitted commits. |
| `sd annotate <path[@rev]>` | Attribute each line of a file to the commit that last changed it. |
| `sd files [options] [patterns...]` | List tracked files. `-s` requires a path, selector, or `-T` list. Use `-0` for NUL delimiters, `-r` for a revision, `-u` for a live upstream fetch, or `-p` to inspect the live push endpoint. `-p` returns file owners, local HEAD, remote binding, tip, ahead/behind counts, and endpoint identity. |
| `sd print <path[@rev]>` | Print file contents at a specific revision. |
| `sd filelog <selectors...>` | Show revision history for matching tracked files. |
| `sd materialize <path>` | Return base (`HEAD`) and changelist-owned post-image bytes for one file or selected DPK archive. |

See [`DIFF.md`](./DIFF.md) and [`NATIVE-VDIFF.md`](./NATIVE-VDIFF.md) for bundle and viewer details.

## Changelists and commits

Soda tracks multiple named, stackable changelists over one working tree with chunk-level ownership.

| Command | Summary |
| --- | --- |
| `sd change <name>` | Create or protect/unprotect a named pending changelist. |
| `sd change delete <name>` | Delete a named pending changelist. |
| `sd assign [-c <cl>] [-d "<description>"] [-T <file|->] [-0] [-x] [-i] [files...]` | Move opened files between pending changelists; batch literal paths from `-T`, use `-0` for NUL input, `-x` for default-CL ownership only, and `-i` to ignore unmatched unopened files. |
| `sd move [-f] [-n] [-c <cl>] <source...> <destination>` | Move or rename files or directories across disk and pending state, including case-only renames. |
| `sd remove [-u] [-n] [-c <cl>] <path...>` | Remove tracked files from disk and tracking, or keep local bytes (`-u`, ignore rule required) until submit. |
| `sd chunk -c <cl> <file:start-end>` | Assign changed line ranges of a file to a changelist. |
| `sd submit [files...] [-c <cl>] [-d "<msg>"] [-T <file\|->] [-0] [-x] [-i] [-p] [-s <oid>] [-e <oid\|none>] [-b <remote>/<branch>] [-E <id>]` | Positional paths use opened-file selectors. `-T` reads literal paths. `-p` also pushes. With `-p`, use `-s` for the expected parent, `-e` for the remote tip, `-b` for the binding, and `-E` for the inspected push destination. With `-p -s`, Soda publishes only the new commit if its paths match the selection and none remain open. |
| `sd unsubmit` | Reopen the last local submit, or the verified unpublished range, back into a pending changelist. Works on the default stream and on named streams. `sd undo` puts the commits back. |
| `sd reword` | Reword a pending changelist description or rewrite the current `HEAD` commit message. |
| `sd revert [paths...]` | Discard pending changes (`-c <cl>` / `-a`) or revert a submitted change into a new pending changelist. |
| `sd rewind <selectors@rev>` | Rewind tracked files to a past revision while leaving `HEAD` unmoved. |
| `sd clean` | Remove untracked files and empty directories after writing a recovery snapshot archive for files (`-x` also removes ignored files and empty directories). Nested Git repositories are kept. |

## Streams and remote sync

Every worktree is always on a stream. `default` is the base stream and the only stream backed by an attached Git branch. Named streams remain detached and never create local Git branches.

| Command | Summary |
| --- | --- |
| `sd stream` | List streams and show the active stream. |
| `sd stream create <name>` | Create a named stream and switch to it. |
| `sd stream switch <name>` | Switch to an existing stream (`default` returns to the base stream). |
| `sd stream delete <name>` | Delete a named stream, switching back to `default` first when active. |
| `sd stream bind <remote>/<branch>` | Persist the current stream's remote bind without altering `HEAD`, local files, or Git `@{u}`. |
| `sd stream unbind` | Clear a named stream bind, or restore `default` to `init.defaultBranch`. |
| `sd stream compact` | Collapse unpushed commits on the current stream onto a verified base tip while preserving tree bytes. |
| `sd pull` | Reconcile the current stream inbound without publishing. On the default stream, replay local commits on the remote tip. Use `-M merge` for a merge commit. Use `-f` to back up local work and adopt the exact remote tip. |
| `sd push` | Publish the current stream. `-n` reads `pushEndpointId` and the live `remoteTip` without updating tracking refs. An absent branch has no `remoteTip`. Use `-E <id>` to require the destination from preview or live `history -u`, `-s <oid>` for the exact local HEAD (40 hex digits, nonzero), `-e <oid\|none>` for the remote tip, `-b <remote>/<branch>` for the binding, `-f` for a lease-protected rewrite, or `-t <target>` for explicit PR target provenance. |
| `sd sync` | Reconcile inbound and publish the current stream (`pull` then `push`). `-M` and `pull.integrationMode` select rebase or merge, as for `sd pull`. Pass `-k` to skip lifecycle hooks for one run. |

On `default`, bind a remote with `sd stream bind origin/main`, then run argumentless `sd pull` and `sd push`. Explicit branch arguments on `default` (such as `sd push main` or `sd pull main`) are rejected to prevent accidental cross-branch publication.

See [`STREAMS.md`](./STREAMS.md) for the complete stream model.

## Conflicts and merges

Conflicts are stored as structured records rather than aborting a rebase into a broken state.

| Command | Summary |
| --- | --- |
| `sd conflicts` | List carried conflicts recorded by a stream pull or merge. |
| `sd resolve <path> [-r mine|other|base]` | Accept an edited conflict file, select a conflict side, or accept an edited dependent file touched by the active merge. |
| `sd continue` | Continue the resolved transaction while retaining unrelated staged and working edits uncommitted. |
| `sd abort` | Abort the active conflict transaction and restore the pre-transaction worktree. |
| `sd merge <stream>` | Merge a local stream into the current stream. |
| `sd merge abort` | Abort an in-flight merge and restore pre-merge state. |
| `sd merge continue` | Finalize an in-flight merge after resolving conflicts. |
| `sd merge ancestry` | Record remote ancestry while retaining the current working tree. |

See [`CONFLICTS.md`](./CONFLICTS.md) for conflict flows and side-role semantics.

## Sidequests

Sidequests isolate work in disposable worktrees tied to a stream. On Windows ReFS volumes (including Dev Drives), `sd sidequest start` uses block cloning (`FSCTL_DUPLICATE_EXTENTS_TO_FILE`) when a clean donor worktree lives on the same volume.

| Command | Summary |
| --- | --- |
| `sd sidequest <action>` | Manage sidequests: `start`, `list`, `path`, `status`, `inspect`, `review`, `refresh`, `finish`, `close`, `abandon`, `diagnose`, and `recover`. |
| `sd sidequest list -a` | List the sidequests of every repository from any directory. |
| `sd sidequest reclaim` | Reclaim registered orphan sidequests from the repository or profile scope. |

In a PR-backed sidequest, ordinary `sd sync` pulls and pushes only on the bound source branch. Explicit `sd pull <target>` is permitted only when `<target>` matches the recorded PR target on the bound remote. Once `sd push` publishes the sidequest, close it with `sd sidequest close <name>` after review or discard it with `sd sidequest abandon <name>`.

See [`SIDEQUEST.md`](./SIDEQUEST.md) for the complete sidequest lifecycle, donor rules, and `cow` status fields.

## Packs, shelves, and labels

| Command | Summary |
| --- | --- |
| `sd pack` | Pack a change, captured diff (`-p`), or sidequest (`-s`). Use `sd pack -u [-r <rev>] -o <external.dpk>` for unpushed and working changes together. |
| `sd apply -f <file.dpk>` | Apply a `.dpk` archive into a new pending changelist. |
| `sd shelf save` | Save a pending changelist into `.sd/shelves/<id>.dpk` and mint a shelf ID. |
| `sd shelf list` | List existing shelves. |
| `sd shelf show [id]` | Show files captured by a shelf (omitted ID selects the sole shelf). |
| `sd shelf restore [id]` | Three-way merge a shelf onto current `HEAD` into a pending changelist and remove the shelf. |
| `sd shelf delete <id>` | Delete a shelf archive. |
| `sd label <name>` | Create a label (Git tag). |
| `sd label delete <name>` | Delete a label (Git tag). |
| `sd labels` | List labels (Git tags). |

See [`PACK-FORMAT.md`](./PACK-FORMAT.md) and [`AGENTIC.md`](./AGENTIC.md) for pack format and step-by-step replay workflows.

## Journal, undo, recovery, and maintenance

| Command | Summary |
| --- | --- |
| `sd journal` | Inspect local journal operation history. Use `sd report create` to package journal evidence. |
| `sd undo <event-id>` | Undo a captured local `sd` operation by journal event ID. It refuses to remove published commits. |
| `sd redo <event-id>` | Redo an operation previously undone with `sd undo`. |
| `sd recovery` | Inspect, export, import, or repair explicit Soda recovery artifacts. `sd recovery shelve <event-id>` turns work that undo or redo set aside into a shelf. |
| `sd doctor [fix] [-w <directory>]` | Verify environment, hooks, worktree ledgers, sidequest state, and schemas. `sd doctor fix` repairs each finding and saves replaced files in `.sd/damaged-state`. `-w` runs in each sd repository below the directory, at any depth. |
| `sd repair` | Preview or execute a safe `default`-stream repair transaction. |
| `sd hooks status` | Report live managed-hooks state without auto-reconciling contention. |
| `sd hooks rebind` | Back up and rebind valid copied hook provenance to the current checkout. |
| `sd report create` | Create a diagnostic report zip archive in the system temp directory. |
| `sd report inspect <zip>` | Inspect a diagnostic report bundle. |
| `sd config` | Get, set, list, migrate, and manage profile, workspace, and repo-default Soda settings. |
| `sd update [-n]` | Sync the local Soda source checkout and reinstall `sd` with Cargo only if needed. `-n` previews and changes nothing. |
| `sd schema` | Emit the machine-readable command and type catalog (`-s` for summary). |
| `sd help [command]` | Show human-readable help for a command or topic. |

See [`JOURNAL.md`](./JOURNAL.md), [`CONFIG.md`](./CONFIG.md), [`GIT-INTERLOCK.md`](./GIT-INTERLOCK.md), and [`WORKSPACE.md`](./WORKSPACE.md).

## Developer commands

Developer-only commands live under `sd dev` and manage local diagnostics and guard overrides.

| Command | Summary |
| --- | --- |
| `sd dev git-interlock disable -d "<reason>"` | Disable raw-Git interlock hooks locally for this repository (reported by `sd doctor`). |
| `sd dev git-interlock enable` | Re-enable raw-Git interlock hooks locally for this repository. |
| `sd dev git-interlock status` | Report the local Git interlock bypass state. |
| `sd dev perf on` | Enable sticky performance-breakdown capture into `.sd/perf/` for every `sd` command in this repository. |
| `sd dev perf off` | Disable sticky performance-breakdown capture. |
| `sd dev perf status` | Report whether performance-breakdown capture is enabled. |

See [`PERFORMANCE.md`](./PERFORMANCE.md) for performance capture details.
