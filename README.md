# soda

> **Agentic-first version control for ordinary git repos.** One binary, `sd`,
> drives the whole day-to-day loop — with **chunk-level changelists**,
> **stream-first defaults**, **first-class conflicts**, and **JSON-first output** —
> while the workspace stays a plain git repo you can still open in `git`, VS
> Code, or any git client.

`soda` is built for how coding agents actually work: a long series of small,
revisable steps, often across machines, often appending to shared files. git's
single index, branch ceremony, and abort-on-conflict reconcile all fight that
workflow. `soda` replaces the daily surface with a stream-first default model
that fits it, and keeps git underneath as the storage and interop boundary
(commits, branches, PRs on the remote). In an sd-powered repo, raw Git commit
and push are guarded so agents get a clear error that points them back to
`sd submit` or `sd push`.

`soda` is written in Rust and released under MIT. The working tree is a
normal git repo: `soda` adds one ignored `.sd/` workspace directory and installs
repo-local managed Git hooks for the raw-Git interlock. `sd uninit` removes the
managed hooks and repo workspace when you want to return the checkout to plain
Git.

## What makes it different

Each of these replaces a specific piece of git friction. Read them as "what
`soda` does that `git` does not."

### Changelists, down to the chunk

git has one staging area: a file is staged or it isn't. `soda` has **N named,
stackable changelists** over the working tree. A changelist (CL) owns a set of
changed lines, and ownership is **chunk-level** — the changed lines of a *single
dirty file* can belong to several CLs at once. Edit normally; `soda`
auto-discovers the change into the `default` CL, and `sd chunk` reassigns ranges
from there.

```bash
# edit src/auth.rs — two unrelated changes in one file
sd chunks src/auth.rs                 # read chunk boundaries + ownership
sd chunk -c fix-auth src/auth.rs:10-14
sd chunk -c refactor src/auth.rs:40-58
sd submit -c fix-auth -d "tighten auth check"   # land just that CL
# If that last submit was local only:
sd unsubmit
# To discard the reopened CL instead of keeping it:
sd revert -c <cl> -a
```

Ownership is content-anchored, so it survives line shifts, and the union of
every CL's content for a file reconstructs the working-tree bytes exactly.

### Streams, not branches

Every worktree is always on a stream. The reserved `default` stream is the base
stream; it is not a no-stream state. `default` is the only stream that may be
backed by a git branch, with HEAD attached, and that branch is an implementation
detail of the default stream's binding. Named streams remain detached and never
appear as git branches. `sd status` and `sd history` are stream-first views;
`sd push` and `sd pull` operate from the current stream context. `sd sync`
reconciles and publishes the attached `default` stream, and `sd stream switch default`
returns to the base stream.

```bash
sd stream create feature-x        # fork a hidden stream and switch to it
# ...work, sd submit...
sd history                 # smartlog: streams + their stacks
```

See [`docs/STREAMS.md`](./docs/STREAMS.md) for the full model.

Use `sd config set push.blocked true` to block push, sync, and publishing repair
in every worktree and sidequest of this repo. Pull, local conflict resolution,
and local commits remain available. There is no force bypass. Set the value to
`false` to allow pushes again. See [`docs/CONFIG.md`](./docs/CONFIG.md).

Use `sd config set commit.blocked true` to block every new Soda-created commit
across the repo, including submit, merge commits, rebases, commit-producing
sidequest folds, and compact.
The default is `false`. Fetch, fast-forward moves, previews, recovery, and
publishing existing commits remain available under their existing rules.
Set it to `false` to allow commits again. See [`docs/CONFIG.md`](./docs/CONFIG.md).

On the reserved `default` stream, retarget the soda remote bind, then pull and
push with no branch argument:

```bash
sd stream bind origin/main   # persist soda bind; does not write Git @{u}
sd pull                      # inbound from the bound remote branch
sd push                      # publish to the bound remote branch
```

`sd push main` and `sd pull main` on `default` refuse. `sd status` shows the
attached git `branch`, the soda `remote`/`remoteBranch` bind, and Git `upstream`.
`sd doctor` does not rewrite a valid bind that differs from the attached branch.

### PR-backed sidequests

A bound stream can stay remote-facing while the actual work happens in an isolated sidequest worktree. The stream owns the bound remote branch and the recorded PR anchors; the sidequest owns the disposable checkout.

```bash
sd stream create review
sd pull teammate-review-branch              # adopt + bind the review branch
sd sidequest start pr-review -e review
cd "$(sd sidequest path pr-review | jq -r .data[0].path)"
# ...edit, sd submit...

# Ordinary bound sync is pull + push on the bound source branch only.
sd sync
# Pull the exact recorded PR target from the bound remote only when needed.
sd pull main                                # only when main is the recorded PR target
sd conflicts -c                       # if branch divergence is reported
sd resolve <path> -u                 # or -i / -b
sd continue                                 # only after resolving reported conflicts
sd push                                     # publish to the preserved review binding
```

Inside a PR-backed sidequest, ordinary `sd sync` performs a pull followed by a
push using only the bound source branch and bound remote. It never chooses the
recorded PR target. An explicit pull such as `sd pull main` is separate and is
accepted only when `main` is the exact recorded PR target from that bound remote;
a different branch or remote is rejected before fetch. The target pull preserves
the branch binding. A clean divergence is finalized immediately as a local
two-parent merge and leaves no transaction-owned files opened. Only a conflicted
pull requires `sd resolve` and `sd continue`.
These safeguards belong to the named stream, not the worktree: the same bound
source/recorded-target allowlist applies when the stream is current in the main
worktree or inside a sidequest.

Publishing can be explicit with the executable command
`sd push <branch> -t <target>`. Supplying `-t` records explicit
target provenance. When `-t` is omitted, soda uses the repository default
target and records repo-default provenance instead. A successful `sd push`
transitions an active PR-backed sidequest to `published`; `sd sidequest finish`
refuses a published sidequest and directs you to `sd sidequest close <name>` after
review or `sd sidequest abandon <name>` when discarding it.
The prose labels `sd sidequest close <name>published` and
`sd sidequest abandon <name>published` describe the published lifecycle; they
are not additional command arguments. Run the executable forms above.

An explicit recorded-target pull may report `target-contained` when the target
already contains the review stream. That is an allowed fast-forward outcome;
the following argumentless `sd push` may make the review empty, which is a normal
result. If a bound `sd sync` conflicts, resolve it and run `sd continue`; that
finalizes and publishes the bound review branch, so do not run `sd sync` again.

### Conflicts are first-class

On a stream, `sd pull` **rebases** your work onto the advanced base and **never
hard-aborts**. A conflict becomes structured data — a `conflicted` status plus
one record per unmerged path — with the stream left untouched so nothing is
lost. You resolve and re-run; you never land in a half-broken mid-rebase state.

See [`docs/CONFLICTS.md`](./docs/CONFLICTS.md) for the conflict model, command
flows, side roles, abort/continue semantics, and troubleshooting.

### JSON-only output

Every command emits a structured JSON envelope: `{ ok, command, data }` on
success, `{ ok, command, error, hint }` on failure. Invalid non-help usage also
uses JSON and may include `missingParameter`, `schema`, or `help` pointers. soda
is **JSON-only**: there is no human or tagged output format. The text surfaces
are `sd help`, explicit `-h` screens, and the global `sd -V`
exception. `sd schema` is the machine-readable catalog of every command, flag,
and output shape.

### Packs you can rewind

`soda` treats a change as one logical thing with two first-class forms:

- `sd pack` writes the portable `.dpk` archive form for transport and archival.
- `sd diff` emits the inspectable lossless change-bundle form for tooling and
  rendering.
- `sd diff -s <name>` emits the aggregate stream bundle as a read-only
  preview; DPK <-> diff transforms are separate from `sd apply` support.

Use a pack to back a step up, rewind to it, ship it to another machine, or
replay it later — without ever rewriting git history. The `.dpk` format is
documented in [`docs/PACK-FORMAT.md`](./docs/PACK-FORMAT.md), and the bundle
contract is documented in [`docs/DIFF.md`](./docs/DIFF.md).

For read-only tooling, `sd pack -p` accepts the full read-only Soda diff result
envelope, including its `data` array. Packing preserves each file's explicit
`type` and exact original and changed facet bytes; `format` describes the diff
presentation and does not override the file type. The input remains unchanged.

Use `sd pack -s <name> -o <external-file.dpk>` to back up all net changes in an
active sidequest, including submitted work, all pending changelists, and raw
nonignored edits. Inside the child, `-s .` selects the current sidequest. The
source state stays unchanged. The output must be a new file outside all source
worktrees and Git metadata, in an existing directory. Restore with `sd apply`
at the reported base with matching checkout bytes. This is a final-state delta,
not a history or workspace-state backup. DPKs have no 100-file limit; archives
with more than 100 records use version 7 and need an upgraded reader.

### Your repo stays plain git, with a managed raw-Git guard

Everything `soda` needs that git cannot express lives in a single gitignored
`.sd/` directory next to `.git`. On first use, `soda` also points
`core.hooksPath` at `.sd/git-hooks` so raw `git commit` and `git push` fail with
agent-readable guidance to use `sd submit` or `sd push`. Later `sd` commands
that build context re-point that slot if another manager stole it. Read-only Git
inspection still works. `sd doctor` compares the managed sidecar metadata with the
live Git repo state for the repo path, origin URL, first commit, stream identity,
and hook path. A stolen `core.hooksPath` is reported as contention and restored
on the next sd command. It cross-references each per-worktree ledger with live stream
bindings and Git worktrees, flags orphaned worktree ledger issues, and retains
ledgers with pending changelist files for manual inspection. `sd doctor fix`
removes reclaimable orphan ledgers so `sd status`, `sd push`, and the managed
hooks stay aligned.
`sd uninit` removes the managed hook config and the repo `.sd/` workspace.

Your repo's own **lifecycle hooks still run**. soda reads the repo's
`post-merge` and `post-checkout` bodies in place and invokes them itself, exactly once, at
the user-facing verb boundary: `post-merge` after `sd pull` or `sd sync`
fast-forwards, and `post-checkout` after `sd stream create <name>` or `sd stream switch <name>` moves the worktree.
The argument vector is parity with Git: `sd` passes the same argument vector to
those hooks that Git would, so a hook body that forwards `"$@"` behaves the same
either way. They run only when HEAD actually moved, their output is captured into the JSON
envelope as `data.hooks[]` instead of being printed, and a failing hook is a
warning rather than a rollback. Skip them for a single command with `-k`.

```bash
sd sync -k             # reconcile without running post-merge
sd stream switch feature-x -k # switch without running post-checkout
```

See [`docs/GIT-INTERLOCK.md`](./docs/GIT-INTERLOCK.md) for why these two hooks are
captured but never given a managed dispatcher.

---

See [`docs/SCENARIOS.md`](./docs/SCENARIOS.md) for durable workflows for
changelists, reconciliation, and streams.

## Getting started

```bash
git clone <this repo> ~/repos/soda
cd ~/repos/soda
cargo install --path rust --locked --bin sd
```

Then in any git repo:

```bash
cd ~/repos/my-git-project
sd init             # adopt the repo: creates the .sd workspace (one-time)
# edit src/foo.rs in your editor — soda auto-discovers the change
sd opened
sd submit -d "fix foo"
sd history
```

`sd init` is the one-time adoption step. `sd clone` and `sd connect` adopt for
you as their final step, so a fresh clone is immediately soda-ready. For `sd clone`,
omitting `dir` uses the remote's humanish repository name (for example,
`dreaming` for `https://github.com/supermem613/dreaming`). `sd clone` and
`sd connect` accept `https://`, `http://`, `ssh://`, and `git://` remote URLs
on Windows as well as local repository paths. HTTPS clones use the configured
Git credential helpers, as pull and push do. Every repo-scoped
command needs an adopted repo and fails loud with `run \`sd init\`` until
then. The one exception is `sd status`: on an un-adopted repo it returns a
git-only snapshot flagged `"initialized": false` and creates nothing. soda always initializes git in place, so the git directory is always `<repo>/.git` and the workspace always `<repo>/.sd`, even when the target directory already contains files.

`sd clone`, `sd pull`, `sd push`, and `sd sync` show the current phase and an
animated spinner on terminal stderr while they run. Animation continues during
blocking operations. Redirected stderr and library calls stay quiet, and the
final result format is unchanged.

Building requires a Rust toolchain and Git. Cargo installs the native binary
directly.

### Build and install the Rust CLI on Windows

Windows builds use vendored OpenSSL for SSH. With the MSVC Rust toolchain,
also install Perl and the Visual Studio C++ build tools, including NMake.

To install `sd.exe` from this checkout for the current Windows user, run
`install.cmd` or `build-install-sd.cmd` from the repository root. Both scripts
also work when called by their full path from another directory. `install.cmd`
calls `build-install-sd.cmd`.

The script runs:

```cmd
cargo install --path rust --locked --bin sd --force
```

Run it on each machine with a Rust toolchain and this repository checkout.
Rerun it after changing Rust code to rebuild and replace the installed binary.
Cargo installs executables into its install root's `bin` directory. By default
on Windows, this is `%USERPROFILE%\.cargo\bin`; that directory must be on the
current user's `PATH`. If Cargo uses a custom install root, put that root's
`bin` directory on `PATH` instead.
This is a per-user install, not an install for every Windows account, and it
does not publish or distribute the binary.

### Driving soda from an agent

Snapshot every step as a portable pack and submit once at the end. Each pack is
a rewindable restore point that lives outside the branch, so abandoning or
replaying an approach never rewrites git history.

```bash
STEPS=~/soda-steps/myproject     # any scratch dir; not part of the repo
mkdir -p "$STEPS"
# edit files for a step (soda auto-discovers them into the default CL)
sd pack default -o "$STEPS/01-first-step.dpk"
# edit files for the next step
sd pack default -o "$STEPS/02-next-step.dpk"
# rewind to an earlier step at any time
sd revert -a && sd apply -f "$STEPS/01-first-step.dpk"
# land the finished work as one commit
sd submit -d "what the change does"
```

See [`docs/AGENTIC.md`](./docs/AGENTIC.md) for the full pack-per-step workflow,
including replay across machines and reconciling shared branches.

## Command surface

Commands are grouped by the primitive they serve. `sd schema` is the
machine-readable catalog; `sd help <command>` is the per-command reference.

Path arguments use command-specific families. Opened-file commands such as
`sd assign`, `sd diff`, and `sd chunks` resolve `.`, `...`, globs, and `dir/...`
against opened files under the invocation directory. Tracked-file commands such
as `sd files`, `sd print`, `sd filelog`, and `sd rewind` resolve the same
selectors against tracked files. Single-file commands such as `sd chunk`,
`sd resolve`, and `sd materialize` require one concrete repo file and reject
selectors with guidance.

### Setup & adoption

These are the only commands that create the `.sd` workspace, all through the
shared `initializeOrAdopt` primitive. Every other command requires an already
adopted repo.

| Command | What it does |
| --- | --- |
| `sd init` | Adopt the current git repo: mint the repo identity, install the git interlock, and create the `.sd` workspace. soda initializes git in place with `--initial-branch=main`, so both `.git` and `.sd` stay inside the repo. Idempotent — a no-op success on an already-adopted repo. |
| `sd clone <url> [dir]` | Clone a repo with git, then adopt it as the final step so the fresh clone is immediately soda-ready. Omit `dir` to use the remote's humanish repository name (for example, `dreaming` for `https://github.com/supermem613/dreaming`). |
| `sd connect <url> [dir]` | Attach soda to an existing local repo (recording its origin), then adopt it. |
| `sd doctor [fix]` | Diagnose the workspace; `fix` repairs safe issues or adopts a git-only repo. For missing hook provenance or a managed-hook cycle, `doctor fix -p <user-hook-directory> -o <new-external-backup>` captures an explicit fresh baseline after a verified backup of all affected worktrees. See [Git interlock recovery](docs/GIT-INTERLOCK.md#explicit-fresh-baseline-recovery). |
| `sd hooks status` | Report live managed-hooks state. Contention uses summary `hooks-path-contention`. Does not auto-reconcile. |

### Changelists & chunks

soda has no mark-for-edit step: edit, add, or delete files normally and the
change auto-tracks into the `default` changelist.

| Command | What it does |
| --- | --- |
| `sd opened [<path>]` | Lists opened files grouped by pending changelist (each CL header followed by its files), including per-CL `blockedOperations` when submit is protected. Pass a path to scope to one subtree: only that subtree is walked and only its opened files are shown. A directory with more than 1024 opened files collapses to a single `{ dir, count }` summary; drill in with `sd opened <dir>`. |
| `sd change [<name>] [-b <cl>] [-a <cl>] [-d <reason>] [delete <cl>]` | Create a named pending CL (`sd change <name>`), delete one (`delete <cl>`), or protect/unprotect a CL from submit with `-b` / `-a`. The optional reason is recorded with the block. |
| `sd assign -c <cl> <files...>` | Move opened files between pending CLs (auto-creates the target). `.`, `...`, globs, and `dir/...` match against opened files under the invocation directory. |
| `sd chunk -c <cl> <file>:<a>-<b>` | Assign a file's changed lines to a changelist so one dirty file splits across several CLs. `-d` returns the chunk to default. |
| `sd chunks [<pathspec>]` | List the per-chunk ownership of opened text files (worktree range, HEAD anchor, owning CL) as JSON. The optional pathspec uses opened-file selectors. The structured read paired with `sd chunk`. |
| `sd revert <path>` | Reverts an open file. `sd revert .` selects opened files under the current directory; `dir/...` selects a subtree. Add `-c <cl>` to limit the selection to one pending CL. Bare directories are not selectors. |
| `sd diff [<pathspec>...]` | Diffs opened files against their have-revision (HEAD); JSON carries per-chunk records. Pathspecs use opened-file selectors. `sd diff -i-dpk <file.dpk>` reads a portable pack and reports its reconstructed change read-only. Use `sd diff -i <base> -t <tip>` for a read-only committed range. If `-t` is omitted, the target is `HEAD`. Pending changes do not enter the range. |
| `sd tdiff [target]` | Review captured JSON, DPK files, the working tree, changelists, commits, streams, or history synchronously in the terminal. Interactive terminals expose navigation and the shared seven mutation actions; piped and CI output is deterministic and read-only. |
| `sd vdiff [target]` | Open or serve the visual diff viewer with a progressive review stream that hydrates file bodies in the background and keeps the left pane as jump navigation. Static HTML export with `-o` has been retired as an approved compatibility departure from the immutable reference, not as parity. Use `sd diff` to capture JSON, then open it with `sd vdiff -p <file>` or `sd vdiff -i`; DPK inputs remain supported with `sd vdiff <file.dpk>`. `sd vdiff .` targets the current stream; bare targets try stream first and then a commit-ish or pending changelist, while `-c` forces commit-ish or pending-changelist interpretation. The `sd vdiff ...` alias opens the live viewer with a collapsible **History** pane that lists submitted commits; selecting one swaps the diff pane to that commit (equivalent to `sd vdiff -c <sha>`) and focuses the diff pane on the working tree by default. Use `-m <n>` to change how many commits are listed (default 25). Plain `sd vdiff` and path targets stay two-pane. When a merge is in progress it also renders a 3-pane (base / current / other) conflict resolver with per-chunk **Accept &lt;ref&gt;** actions. |
| `sd submit [-d <desc>] [-c <cl>]` | Builds a git commit from a pending CL and advances HEAD via CAS; blocked CLs are refused before a commit is created. |
| `sd unsubmit` | Takes back the current unpublished local submit (v1): moves the active attached branch or named stream to HEAD's sole parent and reopens the removed add/edit/delete tree delta in one fresh CL. It refuses dirty state, roots, merges, published tips, and publication-proof failures. |
| `sd unsubmit -a [-n]` | Takes back an unpublished range (v2). Range mode refreshes the authoritative upstream and derives its merge base with HEAD, so local commits can be taken back even when the upstream has advanced. It accepts no positional base or long alias, supports merge-containing ranges, proves every removed commit is unpublished, and preserves the aggregate base-to-tip tree delta. The exact preview form is `sd unsubmit -a -n`; `-n` requires `-a`. An empty delta creates no changelist. |

Unsubmit preview is read-only. Its JSON may include `previewBlockers` when the
same preconditions would stop the real history rewrite. A preview with no
`previewBlockers` only confirms that soda can calculate the candidate; it does
not authorize mutation. Index-only staged data is preserved and is reported as
a blocker rather than being cleared. The rule is explicit: actual unsubmit
remains blocked while that data is present.

### Streams & the daily loop

| Command | What it does |
| --- | --- |
| `sd stream` / `sd stream create|switch|delete <name>` / `sd stream bind <remote>/<branch>` / `sd stream unbind` / `sd stream compact` | List streams, or manage them with explicit verbs (the `default` stream is the base stream; `bind`/`unbind` write the soda remote bind and do not write Git `@{u}`). |
| `sd history` | Stream-first history view: the current stream and the other streams, with their unpushed stacks. |
| `sd status` | Unified working-tree view: current stream identity; on `default`, attached git `branch`, soda `remote`/`remoteBranch` bind, and Git `upstream` as three identities; opened files grouped by CL; and a `summary.blockedSubmit` list for CLs protected from submit. Carries `summary.initialized`; on an un-adopted repo it degrades to a git-only snapshot with `initialized: false` and creates no `.sd`. `sd status -s` (alias `sd status -s`) returns only the `data.summary` object without the per-file arrays, for cheap prompt/scripting use. |
| `sd pull [<remote-branch>] [-r <remote>] [-n] [-f]` | Reconcile inbound from the current stream without publishing. On `default`, omit the branch: argumentless `sd pull` uses the soda bind, and `sd pull <branch>` refuses and points at `sd stream bind`. An unbound named stream advances its default base then rebases, **carrying your uncommitted CLs across**. A bound named stream also reconciles its remote branch and records a union merge on true divergence rather than refusing. `-n` previews without mutating. |
| `sd merge <stream> [-f]` | Merge another local stream into the current one (no remote round-trip): records the union merge as a pending transaction, leaves the source stream untouched, and `sd submit` finalizes a 2-parent merge commit. Use `sd merge abort` / `sd merge continue` for an in-flight merge. |
| `sd conflicts [-c]` | List carried conflicts as data. `-c` lists one record per conflict chunk with role-labeled `base`, `current`, and `incoming` data plus advice. See [`docs/CONFLICTS.md`](./docs/CONFLICTS.md). |
| `sd resolve <file> [-a <ref>] [-c <id>] [-u\|-i\|-b]` | Clear a carried conflict for one concrete file. Bare form accepts the reconciled worktree (refuses while markers remain); role flags accept stable conflict sides; `-c <id>` accepts one chunk. |
| `sd continue` | Continue the active conflict transaction after every recorded conflict is resolved. |
| `sd abort` | Abort the active conflict transaction and restore the pre-transaction worktree. |
| `sd push [<remote-branch>] [-r <remote>] [-n]` | Publish the current stream. On `default`, omit the branch: argumentless `sd push` publishes the soda bind, and `sd push <branch>` refuses and points at `sd stream bind`. On named streams `<remote-branch>` creates or retargets the bound remote branch. A rewritten published stream uses a protected `--force-with-lease` update rather than overwriting a moved remote. |
| `sd sync` | Reconcile inbound and publish the current stream in one step. On `default` it uses the soda bind, not a positional branch name. Named streams use `sd pull` unless already bound; a PR-backed sidequest uses ordinary bound `sd sync` on its bound source and review branches. |
| `sd rewind <pathspec>[@<rev>]` | Restore one or more tracked paths to the current worktree from HEAD or a past revision. `pathspec` may be a file, `.`, `...`, `dir/...`, or a glob; `@<rev>` defaults to `HEAD`. |
| `sd revert <pathspec|change>` | Revert an open file or a submitted change. Use a pathspec for files, or a submitted change identifier to reverse a prior change. |

### Sidequests

A **sidequest** is a named, disposable git linked worktree bound 1:1 to a stream:
an isolated unit of work an agent **starts**, builds, then either **finishes**
locally or **abandons**. A sidequest started from a PR-bound stream instead keeps
that stream remote-facing, so the agent can iterate on the PR without leaving the
isolated worktree. Local-only sidequests block remote `sd pull`, `sd push`, and
`sd sync`; PR-backed sidequests use their guarded bound-branch/PR-target pull
flow, ordinary bound `sd sync`, and argumentless `sd push`. See
[`docs/SIDEQUEST.md`](./docs/SIDEQUEST.md) for the full model and troubleshooting.

| Command | What it does |
| --- | --- |
| `sd sidequest start <name> [-r <dir>] [-z <paths...>] [-e <stream>]` | Fork a local stream off the current state, or reuse an existing PR-bound stream with `-e`, and check it out as a linked worktree without switching the caller. `-z` creates a no-checkout sparse worktree that materializes only the requested tracked paths. |
| `sd sidequest list` | List sidequests (name, path, stream, origin stream, state, tip, and `originAhead`: commits the origin gained since the fork point). Bare `sd sidequest` is invalid usage and returns a JSON error with schema and help pointers. |
| `sd sidequest finish [<name>] [-n]` | Finish a local-only sidequest from its origin worktree or from inside the sidequest. `-n` reports the plan. After refresh, finish lands a 2-parent merge and prunes the sidequest. Published PR-backed sidequests use `close`, not `finish`. |
| `sd sidequest refresh [<name>]` | Bring origin changes into the sidequest first. Clean refresh updates the sidequest base; conflicted refresh records conflicts inside the sidequest for `sd resolve` + `sd continue`. |
| `sd sidequest status <name>` | Show whether a sidequest is PR-backed plus its local tip, remote tip, drift, remote binding, and PR anchors. |
| `sd sidequest close <name>` | Retire a clean PR-backed sidequest after the review completes without folding it locally. |
| `sd sidequest diagnose [<name>]` / `sd sidequest recover <name> -t <sha>` | Inspect sidequest health or restore a sidequest stream and worktree to a known-good commit. |
| `sd sidequest abandon <name> [-f]` | Remove a sidequest without finishing it. Refuses uncommitted work unless `-f`. |
| `sd sidequest reclaim [<name>]` | Reclaim a registered orphaned sidequest worktree in the same scope as `sd sidequest list`; without a name it considers every registered orphaned target in scope and reports `removed`, `retained`, or `skipped` if any are retained. |
| `sd sidequest path <name>` | Print the sidequest's worktree absolute path (a CLI can't change your shell's cwd; use for `cd`/scripting). |


### Inspect & history

| Command | What it does |
| --- | --- |
| `sd files <pattern>[@<rev>]...` | Lists tracked files at HEAD or a selected commit, branch, tag, or Git revision expression. One revision on any pattern applies to the whole query; different revision labels are rejected. `.` and `...` select the invocation directory and its descendants. Literal paths and directories resolve from that directory; globs are repo-relative. `*` stays within one path segment; `...` crosses directory boundaries. Legacy `//depot/` prefixes are accepted. |
| `sd print [-q] <pathspec>[@<rev>]...` | Prints committed contents for one or more tracked selectors, with an independent revision per selector. Bare selectors read HEAD; deleted files can be read at an earlier revision. `-q` leaves the JSON records unchanged. A missing file produces an `error` record alongside valid files; an invalid revision fails the command. |
| `sd materialize <path> -c <cl>` | Returns the base (HEAD) and changelist-owned post-image content for one concrete file, with split-file ownership reconstructed. Native diff editors render the two sides without reading `.sd` or rebuilding chunk ownership. Binary (or non-UTF-8) files carry no text but report `baseSize`/`postSize` and `baseSha`/`postSha` (git blob ids) for a native binary delta. |
| `sd describe <cl>` | Shows the full description and file list of a CL. |
| `sd annotate <path>[@<rev>]` | Return per-line blame records for a tracked file. |
| `sd history [-m <n>]` | Stream-first history view for submitted changes and the current stream state. |
| `sd journal [<query>]` | Inspect the local event journal and recovery metadata. |
| `sd filelog <pathspec> [-m <n>]` | Per-file revision history for one or more tracked file selectors. Add `-s <text>` for case-sensitive literal occurrence-count changes. Use `-l <start,end>` with one literal tracked file for evolving line-range patches. |
| `sd revert <pathspec|change>` | Revert open files or a submitted change; pathspecs target files, while a submitted change id reverses an earlier change. |
| `sd reword [<commit-ish>] -d <desc>` / `sd reword -c <cl> -d <desc>` | Rewrite the current commit message or a pending changelist description. |
| `sd undo <eventId>` / `sd redo <eventId>` | Restore or reapply a specific undoable local soda operation. `-n` previews either action. |
| `sd label <name>` / `sd labels` / `sd label delete <name>` | Map labels to git tags. |
| `sd config <get|set|unset|list|path|import>` | Manages soda-owned profile and workspace settings. See [`docs/CONFIG.md`](./docs/CONFIG.md). |
| `sd clean [-n] [-x]` | Remove untracked files after first writing a recovery archive. `-n` previews; `-x` includes ignored files. |
| `sd recovery <scan|export|import|fix>` | Inspect, export, import, or repair soda recovery state. |
| `sd report create` / `sd report inspect <zip>` | Package local diagnostic evidence from the current workspace into a timestamped temp zip, include the latest failed command when available, and inspect an archive summary for processing. |
| `sd help [<command>]` / `sd schema` / `sd doctor` / `sd uninit` / `sd update` | Help text, machine-readable catalog, environment check and repair, clean repo off-ramp, and native self-update via Cargo. |

### Packs & shelves

| Command | What it does |
| --- | --- |
| `sd pack [<cl>] -o <out.dpk>` | Build a portable `.dpk` archive of a pending or submitted CL. `sd pack -p <diff.json> -o <out.dpk>` packs captured diff JSON; `sd pack -i <file.dpk>` and `sd pack -v <file.dpk>` inspect or validate an archive. |
| `sd pack -s <name> -o <external.dpk>` | Back up a registered active sidequest's net submitted, pending, and raw nonignored changes without changing source state. Use `-s .` inside the child. The external output must not exist; restore requires the correct available base. |
| `sd apply [-f] [-c <cl>] <file.dpk>` | Applies a `.dpk` into a pending CL (new by default, named via `-c`). |
| `sd shelf save <cl>` / `sd shelf list` / `sd shelf show <id>` / `sd shelf delete <id>` | Moves a pending CL into a `.dpk` in the `.sd/` workspace (never touches git stash) and prints an immutable shelf id (`s-…`); `save` is a one-way transform that drains the change and restores the working tree to have-rev. `list` shows each shelf's id, source change, and file count; `show`/`delete` address a shelf by its id, with the source change name kept only as metadata. |
| `sd shelf restore <id> [-c <target>] [--keep] [-n] [-d <text>] [-f]` | Restores a shelf by id into the workspace and pops it (one-way, like `git stash pop`). 3-way merges shelved WIP onto current HEAD so sync-then-restore does not overwrite the new base with whole shelved files; pass `--keep` to apply without consuming (like `git stash apply`); `-n`/`-d` preview the plan; `-f` forces whole-file shelved WIP. |

The DPK format is validated against 5598 real archives (100% parse rate,
edit/add/delete actions interop end-to-end). See
[`docs/PACK-FORMAT.md`](./docs/PACK-FORMAT.md) for the archive contract.

The `sd diff` / `sd chunks` JSON contract and the chunk reassignment model — the
blueprint for the visual diff layer — are documented in
[`docs/DIFF.md`](./docs/DIFF.md).

### Visual and terminal review

Use `sd vdiff .` to open a live visual diff for the current stream, or
`sd vdiff -w` to start the local worker and print its diagnostics
without launching a browser. The live result includes `url`, `window`,
`sessionId`, `workerPid`, `logPath`, and `sessionPath`; it intentionally omits
`recordCount` because the worker loads file bodies lazily. Static HTML export
with `sd vdiff -o <file>` has been retired as an approved
compatibility departure from the immutable reference, not as a parity claim.
Use `sd diff` to capture JSON and open it with `sd vdiff -p diff.json` or
`sd diff | sd vdiff -i`; open portable packs with `sd vdiff <file.dpk>`. The
viewer and History pane remain supported. See [`docs/DIFF.md`](./docs/DIFF.md)
for selectors and viewer behavior, and [`docs/OUTPUT.md`](./docs/OUTPUT.md)
for the output schema.

Use `sd tdiff` for the same review data and actions in the current terminal.
`sd tdiff -p diff.json`, `sd tdiff change.dpk`, stream, commit, and
history selectors are supported. When stdout is redirected, `sd tdiff` prints
sanitized read-only text and does not expose mutation controls.

Coming from git? [`docs/GIT-COVERAGE.md`](./docs/GIT-COVERAGE.md) maps each git
workflow to its `sd` form, marks how complete the coverage is, and lists the few
commands you still run with raw `git`.

## Workspace storage

Shell prompts and other status consumers should treat the status snapshot as
stream-first: current stream identity, the reserved `default` base stream,
prompt identity, changelists, opened add/change/delete counts, conflicts,
shelves, and sync divergence. The reusable oh-my-posh integration that projects
it into prompt environment variables lives in
[`extensions/oh-my-posh`](./extensions/oh-my-posh/).

The Windows desktop Obsidian plugin lives in
[`extensions/obsidian`](./extensions/obsidian/). See
[`docs/OBSIDIAN.md`](./docs/OBSIDIAN.md) for its manual commands, settings,
architecture, and local dogfood workflow.

Everything `soda` needs that git cannot express lives in a `.sd/` directory at
the repo root, a sibling of `.git`. `.sd/` is created by exactly one mechanism,
the `initializeOrAdopt` primitive, reached only through `sd init`, `sd clone`,
`sd connect`, or `sd doctor fix`. No other command ever creates it; they fail
loud with `run \`sd init\`` on an un-adopted repo (only `sd status` degrades
gracefully to a git-only snapshot with `"initialized": false`).

```
<repo>/.sd/
  config.json            # workspace config: repo-local soda settings
  meta.json              # clonePrefix, originUrl, firstCommitSha, timestamps
  streams.json           # schemaVersion 3: current stream + explicit current bindings
  cl-counter             # monotonically incrementing pending CL number
  git-hooks/            # managed hooks that block raw git commit and push
  shelves/<id>.dpk      # DPK archive per shelf, keyed by immutable shelf id (no git stash, no refs)
  worktrees/<wt>/
    pending.json         # named pending CLs (default + numbered)
    state.json           # lastKnownHEAD for D8 lazy reconciliation
    scratch.idx          # GIT_INDEX_FILE used during submit; never reused
```

The stream registry at `.sd/streams.json` uses `schemaVersion: 3` and records the
current stream plus the explicit current bindings (including the default stream's
branch binding). `.sd/` lives next to the **common** `.git`, so every linked
worktree shares one `.sd` while keeping its own per-worktree state under
`worktrees/<wt>/`. soda adds `/.sd/` to `.git/info/exclude` when it adopts the
repo — per-clone and uncommitted, so it never shows up as untracked and never
touches the shared `.gitignore`.

The git history itself is untouched: soda writes no commits or trailers until
you run `sd submit`. It does install managed local hooks under `.sd/git-hooks`
and sets `core.hooksPath` to protect the daily loop from raw `git commit` and
`git push`. Original hook files stay in place. The next `sd` command that builds
context re-points a stolen slot. Run `sd uninit` to remove that hook config and
the repo `.sd/` workspace cleanly; it restores the prior hooks path when the live
generation still matches, otherwise it retains the current path. Deleting `.sd/`
by hand also removes the hooks, but Git does not warn about the stale
`core.hooksPath`; use `sd uninit` for the clean path.
(Caveat: `git clean -fdx` / `-X` removes ignored files and would delete `.sd/`;
plain `git clean -fd` is safe.)

User-wide settings live separately in the profile at `~/.sd/config.json`.
Effective config resolves as built-in defaults, profile, workspace, then any
future command-line override. Missing identity values can bootstrap from Git
config for compatibility, but soda config becomes authoritative once set. See
[`docs/CONFIG.md`](./docs/CONFIG.md).

## Drift handling (D8)

`soda` does not own the git ref. The user (or VS Code, or any other tool) can
move HEAD at any time without telling `soda`. Every `sd` invocation does a
**cheap** check: read `.git/HEAD` directly off disk, compare to
`state.lastKnownHEAD`. If equal, no work. If different, run lazy
reconciliation against the new HEAD and update `state.lastKnownHEAD` in place.
Cost in the common case (nothing moved) is one file read.

Reconciliation is silent on benign fast-forward advances. The workspace is
auto-refreshed and opened files keep applying. A drift warning is written to
stderr only when HEAD did something risky: rewound to an earlier commit,
jumped sideways onto a divergent branch, or went unborn. Those are the
states where pending edits could land on the wrong line of history, so
they get a one-line `soda:` notice that tells the user what changed and
to review with `sd opened` before submitting.

Normal commands preserve a removed, owned file as a whole-file deletion. They
keep its changelist, type, and revision, and clear its old text-chunk assignments.
`sd opened` does not restore the file. Use `sd revert -c <cl> <path>` to restore
the file explicitly. Explicit missing-workspace repair retains its HEAD
restoration behavior for stale edit records.

Reverting a pending addition keeps its file bytes and cancels its recorded ownership.
Automatic discovery remains enabled, so retained files can appear again as
additions in `default`. The `sd status` and `sd opened` lists reflect actual
current changes, not stale saved records. To explicitly delete an untracked
retained file, preview with `sd clean -n`, then run `sd clean`; it writes a
recovery archive before removing untracked files.

`sd shelf save` writes a shelf archive before it clears selected work, including
added files. This differs from `sd revert`, which keeps additions on disk.
If selected files no longer match the archive, cleanup stops and preserves the
archive and current work.

Submit resolves canonical Git file names before it checks staged changes. A
refused submit leaves existing staged contents untouched.

## Conventions

The normative engineering principles every change must follow live in
[`docs/PRINCIPLES.md`](./docs/PRINCIPLES.md). The conventions below are the
day-to-day specifics that flow from them.

- **Lean deps.** Add a Rust runtime dependency only with a clear reason.
- **No ambient configuration.** Product behavior uses explicit configuration,
  CLI arguments, or constructor inputs instead of new environment-variable
  contracts.
- **Catalog first.** The Rust command and schema catalogs are the source of
  truth for `sd schema`, docs, help examples, and generated integrations.
- **`schema` lets agents discover the command surface** without scraping help
  text.
- **JSON only.** Every command emits a JSON envelope; there is no human or
  tagged output format. Only `sd help`, explicit `-h` screens, and
  `sd -V` are plain text. Invalid non-help usage returns JSON with schema
  or help pointers. Every command, flag, and output shape is described by
  `sd schema`.

## Development

```bash
cargo build --release --locked
cargo test --workspace --locked
cargo xtask ci
```

`cargo xtask ci` checks all workspace formatting, Clippy, tests, command
catalogs, and the native semantic-lint baseline. Core build and test tools need
Rust and Git, not Node or npm. Generated browser behavior tests use the
Rust-written Boa engine as a development-only dependency.
Golden and repository-dependent CLI-contract fixture setup use the native
initialization service. Help cases use isolated directories without Git or Soda
initialization. Each command under test still runs through the executable.

On Windows, `build.cmd` builds the release binary. `test.cmd` runs all workspace
tests and forwards extra arguments to Cargo. `install.cmd` installs `sd.exe`.

Native maintenance commands:

```text
cargo xtask check-catalogs
cargo xtask ditl --left <sd-binary> --right <sd-binary>
cargo install --path xtask --locked --bin soda-vcs-mode
```

VS Code and Obsidian extensions retain their required JavaScript manifests and
tools under `extensions/`. They are separate from the native core CI gate.

CI runs on Ubuntu + Windows via GitHub Actions
(`.github/workflows/ci.yml`).

## Project structure

```
Cargo.toml             # Native workspace and shared lockfile
xtask/                 # Rust CI, DITL, reference capture, and skill resolver
rust/
  src/main.rs           # Executable entry point
  src/lib.rs            # Command dispatch and runtime funnel
  src/                  # Commands, Git engine, workspace, journal, and schemas
  tests/                # Rust integration and contract tests
  tools/soda-lints/     # Repository-specific Rust lints
extensions/
  obsidian/             # TypeScript Obsidian extension
  vscode/               # TypeScript VS Code extension
```

## Git workflow coverage

For each git workflow mapped to its `sd` form with a coverage status, see
[`docs/GIT-COVERAGE.md`](./docs/GIT-COVERAGE.md).

## License

MIT
