# Sidequests: disposable worktrees for local folds and PR iteration

A **sidequest** is a named, disposable git **linked worktree** bound 1:1 to a
[stream](./STREAMS.md): an isolated unit of work an agent (or you) **starts** and
builds in its own directory. A local sidequest **finishes** by folding into its
origin repo or **abandons** its work. A PR-backed sidequest reuses a review stream
and uses `sync`, `status`, and `close` to iterate remotely. It is soda's answer
to "send the agent off to do a contained task, then bring it home, iterate on its
PR, or throw it away."

---

## The one-paragraph mental model

`sd sidequest start feature-x` forks a **local** stream off your **current state** and
checks it out in a **separate directory**. You (or an agent) work there with the
normal `sd` loop — edit, `sd submit` — building commits on the sidequest stream.
When the work is done, finish is **refresh-first**. `sd sidequest finish
feature-x -n` tells you whether the sidequest is stale. If the origin
moved, `sd sidequest refresh feature-x` brings those origin changes into the
sidequest worktree first. Once the sidequest is refreshed and conflicts, if any,
are resolved there, `sd sidequest finish feature-x`, run from the origin
worktree, merges the sidequest stream back into its origin stream or the default
branch as a **2-parent merge commit**, then removes the worktree, the stream ref,
and the sidequest's workspace state. Nothing touches a remote.
Finishing into a local default branch keeps the origin HEAD attached to that
branch, so `sd push` and `sd sync` can publish the folded work. Named-stream
origins remain detached.

Native start records the child worktree's active stream before it reports
success. Its detached HEAD is intentional: `sd submit` advances the registered
named stream, not the origin branch.

Fold and refresh commits use the resolved `user.name` and `user.email`
for both author and committer. Workspace values take precedence over profile
values, then Git configuration. Both operations use the origin's shared
workspace configuration, including refresh completed with `sd continue`.
Missing values use native Git-compatible account
defaults, including the standard Git `EMAIL` fallback and a qualified account
or host domain. If a valid default cannot be obtained, the command reports an
error instead of writing a synthetic `soda@localhost` identity.
An explicitly empty Git `user.email` is retained as an empty author and
committer email, as Git permits. It is not a missing value.
An explicitly empty Git `user.name` is invalid. Git `user.useConfigOnly`
prevents account defaults when a required identity value is missing.

For an older child that reports `default` despite belonging to a registered
named sidequest, first verify the registered stream and that its tip equals
the child's HEAD. With a build that supports same-tip preservation, run
`sd stream switch <registered-stream>` in that child to select its owner
without resetting staged or working files. A dirty switch to a different tip
refuses. Do not attach the child to an arbitrary branch or infer its owner
from the directory name.

---

## Disable sidequests for a repository

Sidequests are enabled by default. Use the workspace config to disable or
re-enable the capability for the current repository:

```bash
sd config set sidequest.enabled false
sd config get sidequest.enabled
sd config set sidequest.enabled true
sd config unset sidequest.enabled
```

When disabled, `start`, `finish`, `refresh`, and `recover` fail with `soda:
sidequests are disabled in this repo.` Ordinary `sd sync` also fails when run
inside an existing sidequest. Read and cleanup commands remain available and
include `enabled: false` in successful and error responses. This keeps existing
sidequests inspectable and allows `abandon`, `close`, and `reclaim` to remove
them.

---

## PR-backed sidequests ✅

A sidequest can inherit an already-bound review stream instead of forking a new
local-only child stream:

```bash
sd stream create review
sd pull teammate-review-branch
sd sidequest start pr-review -e review
```

The stream remains the remote-facing identity and records both its bound remote
review branch and the PR target. The sidequest remains a disposable worktree
over that stream. Its ordinary bound pull/push loop is:

```bash
# In the PR-backed sidequest worktree:
sd pull                                     # pull the bound source/review branch
sd sync                                     # pull that bound source, then push it
sd pull main                                # separate: exact recorded PR target
sd conflicts -l                       # if branch divergence is reported
sd resolve <path> -u                 # or -i / -r base
sd continue                                 # only after resolving reported conflicts
sd push                                     # publish to the bound review branch
```

Argumentless `sd pull` uses the bound remote and bound source/review branch.
Ordinary `sd sync` uses only that same bound source branch, then pushes the
current stream to the bound review branch; it does not select the PR target.
An explicit pull such as `sd pull main` is separate and is allowed only when
`main` is the exact recorded PR target from that same bound remote. A different
branch or remote is rejected before fetch, and the target pull never replaces
the review binding. A clean divergence finalizes immediately as a local
two-parent merge and leaves no opened transaction files. A conflicted pull keeps
the transaction for `sd resolve` and `sd continue`.

Use the executable command `sd push <branch> -t <target>` when publishing
with explicit target metadata. Supplying `-t` records explicit target
provenance; without it, the repository default target is used and recorded as
repo-default provenance. A successful push transitions an active sidequest to
`published`. Published sidequests cannot finish locally; use `sd sidequest close
<name>` after review completion or `sd sidequest abandon <name>` if the review is
discarded.
The prose labels `sd sidequest close <name>published` and
`sd sidequest abandon <name>published` describe the published lifecycle; they
are not additional command arguments. Run the executable forms above.

An explicit recorded-target pull may report `target-contained` when the target
already contains the review stream. This is an allowed fast-forward outcome, and
the following argumentless `sd push` may make the review empty. If a bound
`sd sync` conflicts, resolve it and run `sd continue`; that finalizes and
publishes the bound review branch, so do not run `sd sync` again.

This lifecycle does not change local-only semantics: a local sidequest still
uses `sd sidequest refresh` in its own worktree and then
`sd sidequest finish` from the origin worktree.

---

## Why sidequests exist (and why "sidequest", not "workspace")

soda is built for coding agents. The cleanest agent loop is: spin up an isolated
workspace, let the agent build a feature without disturbing the main checkout, then
fold the finished work back in one clean step — or throw the whole attempt away.

jj/jujutsu has "workspaces" (`jj workspace add`/`forget`) — but a jj workspace is a
**neutral** parallel checkout: it has no "finish" step, because every workspace's
commits already live in jj's shared store, so you integrate with ordinary history
ops. soda's concept is the opposite: it has a real **lifecycle** with terminal
states. `finish` performs an actual local merge, `close` retires a PR-backed
sidequest, and `abandon` discards the work. A lifecycle wants lifecycle verbs,
so soda names it a **sidequest** with **start / finish / close / abandon**, not a
place-noun.

It reuses soda's existing primitives:

- **Streams** are the line of work the sidequest carries.
- **The merge engine** (`recordMerge` / `finalizeMerge`, the same one behind
  `sd merge` and divergence reconcile) does the fold-back, so conflicts are
  first-class data, never a hard abort.
- **Linked worktrees** share one object store and one `.sd/`, so fold-back is a
  cheap local ref merge with zero transport.

A sidequest is the **physical** layer (a checkout dir + lifetime), orthogonal to
the logical Branch / Stream / Changelist layers.

---

## How it maps to git (the honest mechanics) ✅

`sd sidequest start <name>` is **not a clone**. It is:

```bash
git worktree add --detach <root>/<name> refs/sd/streams/<name>
```

- The git **object store** (`.git`) is **shared** via the common git dir — zero
  object copying.
- soda's **`.sd/`** is **shared** too; the sidequest only gets its own small state
  bucket at `.sd/worktrees/<name>/`.
- The sidequest **stream ref** `refs/sd/streams/<name>` is shared, so commits the
  sidequest submits are instantly visible to the origin worktree.
- The only real disk cost is the **working-tree checkout** in the new directory.

A Soda worktree-ledger is the per-worktree state record under `.sd/worktrees/<name>/`;
it is not the Git worktree directory itself. `sd doctor` checks that ledger against
live stream bindings and Git worktrees, and it can flag orphaned ledgers that are
safe to reclaim. `sd doctor fix` removes reclaimable orphaned ledgers, while
ledgers with pending changelist files are retained for manual inspection.

The sidequest name is one identity across four layers: the registry key, the
stream name, the git worktree dir basename, and soda's per-worktree state key.
The name is **globally unique**: `start` refuses a name already used by any
sidequest, so a sidequest is addressable by name from anywhere.

The sidequest registry is **global**: one file at `~/.sd/sidequests.json` holds
every sidequest across every repo. Each entry carries a `repoRoot` backlink to
its origin repo, so the repo-free verbs (`list`, `path`, `abandon`) can reach
back into the origin without the cwd being inside it. Per-worktree soda state
still lives in the origin repo's shared `.sd/worktrees/<name>/`; only the
registry of which sidequests exist went global.

For sparse sidequests, `sd sidequest start <name> -w <path>` changes the
checkout mechanics: it creates a no-checkout worktree (`git worktree add
--detach --no-checkout`), initializes cone-mode sparse-checkout, and
materializes only the requested tracked paths. Repeat `-w` for each path. The sidequest still shares the
object store and `.sd/` state, but the worktree starts as a sparse checkout
that excludes unrelated tracked files. Invalid sparse paths are rejected before
the sidequest is registered, so a failed sparse start does not leave an active
sidequest entry.
Nested directories such as `src/cli` retain cone semantics: files in the
repository root and ancestor directories remain materialized, selected
directories include their descendants, and sibling subtrees have skip-worktree
index entries. The public native and frozen controls compare these bytes,
patterns and flags, then read committed selected content with `sd print`.
This uses an ordinary index, not the unsupported sparse-directory index format.
Both runtimes currently report absent skipped files as pending deletes in
`sd opened`; that shared discovery limitation is not selected-only correctness.

Set `sidequest.sparse` to make sparse sidequests the default for a repo:

```bash
sd config set sidequest.sparse src,docs
sd sidequest start feature-x
```

`sidequest.sparse` is a comma-separated list of repo-relative paths. It applies
only when `-w` is omitted; explicit `-w <path>` values override the
configured value for that start.

### Large monorepo sparse presets

For very large monorepos, avoid putting the whole checkout under every
sidequest. Pick a short root, disable automatic setup when the repo has its own
heavyweight bootstrap, and configure a coarse sparse preset that covers the
target workstream plus shared build/config folders:

```bash
sd config repo-defaults set -p <repo-url> sidequest.root C:\s
sd config repo-defaults set -p <repo-url> sidequest.setup off
sd config repo-defaults set -p <repo-url> sidequest.sparse <shared-config>,<target-source>,<shared-libraries>,<repo-tools>
```

Then apply the defaults from that repo:

```bash
sd config repo-defaults apply -n
sd config repo-defaults apply
sd sidequest start sparse-trial
```

Prefer a coarse source preset over a tiny direct-target preset when the repo's
build graph has many transitive workspace dependencies. A sparse tree containing
only the immediate app folders is often not build-complete. After the sidequest
starts cleanly, run the repo-specific build or dev-server command inside the
sidequest before claiming that workstream is fully ready.

### Recovery for stale checkout markers

If a from-inside finish advanced the origin ref but the origin checkout still
lags behind, `sd recovery scan` reports a `stale-checkout-marker` with the
worktree, `from`, `to`, and action fields. `sd doctor` reports the same state as
a `semantic-recovery` issue. Repair through sd:

```bash
sd recovery scan
sd doctor
sd recovery fix      # or sd doctor fix
sd recovery scan
sd opened
```

The good state after repair is no stale checkout marker for the worktree, no
opened changelist created by the stale checkout, and a clean status against the
current HEAD. The operator cookbook lives in
[../.claude/skills/sd/references/recovery.md](../.claude/skills/sd/references/recovery.md).

`sd recovery export -o <file>` writes a portable recovery archive. Use
`sd recovery import -i <file>` to restore one, then run `sd recovery scan`
or `sd doctor` to confirm the workspace state.

### Staged index recovery

An unsubmit preview is read-only and may report `previewBlockers`. When the
blocker is index-only staged data, preview preserves it and warns on stderr.
Actual mutating commands save an exact index backup and unstage all paths
without changing worktree bytes. Preview success does not waive the remaining
sidequest recovery, refresh or unsubmit preconditions.

---

## Dependency auto-setup on start ✅

Because the working-tree checkout only materializes **git-tracked** files, and
`node_modules/` is gitignored, a fresh sidequest worktree starts with **no
installed dependencies**. Tools resolved from `node_modules/.bin` (oxlint, tsc,
the build) would fail with "not recognized" until you installed by hand.

To make the worktree usable immediately, `sd sidequest start` runs a
**best-effort dependency bootstrap** right after the sidequest is registered. It
detects the project's package manager from the checkout and runs a
**noninteractive** install:

| Detected in the worktree root | Action |
| --- | --- |
| `rush.json` | **Skipped** with a hint; Rush installs are heavyweight and environment-specific, so soda never auto-runs them. Run `rush install`/`rush update` yourself. |
| `packageManager` field in `package.json` | Honored via **Corepack** (`corepack yarn/pnpm/npm ...`) so the repo's pinned tool version is used. |
| `pnpm-lock.yaml` | `pnpm install --frozen-lockfile` |
| `yarn.lock` | `yarn install --immutable` |
| `package-lock.json` / `npm-shrinkwrap.json` | `npm ci --no-audit --no-fund` |
| `package.json` only | `npm install --no-audit --no-fund` |
| none of the above | Skipped silently (not a Node project). |

For sparse sidequests, bootstrap is scoped to the materialized tree rather than
the whole worktree. In Yarn Berry workspaces, `sd sidequest start -w ...`
uses `yarn workspaces focus` when the `workspace-tools` plugin is available; if
it is missing, the bootstrap fails clearly on the start record. Non-sparse setup
still runs the full install path.

The outcome is reported on the start record as `bootstrapStatus`
(`installed` / `skipped` / `failed`) with `bootstrapCommand`, `bootstrapReason`,
and any `bootstrapHint` or `bootstrapNodeWarning`, and is persisted on the
sidequest entry so a failed or interrupted install stays visible.

Native `sd` reports `base`, `originStream`, `status: "started"`,
`bootstrapStatus`, and `bootstrapReason` on the start record. These response
fields do not change the registry's lifecycle states. Native setup runs in the
registered child worktree, inherits the caller's environment, and never rolls
back the worktree or registry after a setup failure.

**Contract, stated honestly:**

- It **installs only**; soda does not run a build. Run your build/test the normal
  way after the worktree is set up. `dist/` is regenerable, so a build is a task
  step, not a bootstrap need.
- It is **best-effort**. A failed or timed-out install **never** rolls back the
  sidequest — the worktree stays and the failure is reported so you can rerun the
  install manually.
- Setup has a 10-minute deadline and captures at most 256 MiB of combined
  stdout/stderr. A timeout or output overflow is reported as failed bootstrap;
  owned descendants are terminated before the command returns.
- Installing populates `node_modules/.bin`, so `npm run lint` / `npm test` work.
  A bare `oxlint` on your shell `PATH` still needs the package runner.
- Install runs the project's `postinstall` scripts, i.e. repo code. This is fine
  for trusted repos; it is a deliberate consequence of installing.
- If a `.nvmrc` / `.node-version` requests a different Node major than the one
  running, soda warns but does not switch Node.

Control it per invocation or by config:

```bash
sd sidequest start feature-x -pup off       # skip bootstrap for this start
sd sidequest start feature-x -pup install    # force install; fail loud if undetectable
sd config set sidequest.setup off                # default off for this repo
```

`sidequest.setup` accepts `auto` (default), `install`, or `off`. See
[`CONFIG.md`](./CONFIG.md).

---

## Lifecycle walkthrough ✅

For an unborn repository, land one baseline changelist with `sd submit` first.
This creates the repository root commit; `sd sidequest start` then works normally.

```bash
# On main (the default stream). Fork a sidequest at the current HEAD.
sd sidequest start feature-x -O worker-a
# -> creates refs/sd/streams/feature-x at HEAD,
#    git worktree add --detach <root>/feature-x,
#    registers the sidequest. The JSON "path" is where it lives.

# A sparse sidequest creates a no-checkout worktree and only materializes the
# requested tracked paths.
sd sidequest start feature-x -w src/cli -w docs
# -> creates cone-mode sparse-checkout, materializes only src/cli and docs,
#    and rejects invalid sparse paths before the sidequest is registered.

# Or configure sparse defaults for this repo and omit -w.
sd config set sidequest.sparse src/cli,docs
sd sidequest start feature-y

# Work in the sidequest dir (a separate checkout). soda's CLI cannot move your
# shell, so cd there yourself; an agent just uses the returned path as its cwd.
# 'sd sidequest path feature-x' prints the path for scripting.
cd "$(sd sidequest path feature-x | jq -r .data[0].path)"
# ...edit files; soda auto-discovers them...
sd submit -d "first step"      # commits onto refs/sd/streams/feature-x

# Preview the fold-back. Run this from the ORIGIN worktree.
cd <origin-repo>
sd sidequest finish feature-x -n

# If the origin moved, refresh first. Conflicts are resolved inside the sidequest.
sd sidequest refresh feature-x
cd "$(sd sidequest path feature-x | jq -r .data[0].path)"
sd conflicts -l
sd resolve app.txt -u     # or -i / -r base / manual edit + bare resolve
sd continue

# Fold the refreshed work back into the origin LOCAL repo.
cd <origin-repo>
sd sidequest finish feature-x  # or just 'sd sidequest finish' if it's the only one
# -> 2-parent merge commit on the origin (main, or a named origin stream),
#    no remote touched, then prunes the worktree + stream ref + state.

sd sidequest list              # list sidequests (with origin drift, see below)
sd sidequest abandon feature-x # remove a sidequest WITHOUT finishing (-f to force)
```

What you **never** typed: `git worktree add`, `git worktree remove`,
`git merge`, or any remote command.

---

## Recover a partial finish with tracked Soda metadata

Older versions could advance the origin to a fold commit and then refuse to
check out tracked `.sd` metadata. A normal finish now refuses that metadata
before it advances the origin. Do not submit the apparent checkout changes,
reset the origin, or delete live `.sd` files to repair an earlier partial finish.

Run the recovery from the recorded origin worktree. Use the exact fold commit
from the failed finish:

```text
sd sidequest finish feature-x -t <existing-fold> -n
sd sidequest finish feature-x -t <existing-fold>
sd sidequest inspect feature-x
```

The preview validates the recorded fold graph, sidequest tip, origin and affected
files. It reports `reservedPaths`, `checkoutPaths`, `preserveLiveMetadata`, and
`alreadyCleaned` without changing the commit, index, checkout or registry.

Recovery creates one cleanup commit with the existing fold as its first parent.
If the sidequest has advanced, its tip must descend from the folded sidequest
parent. Recovery includes the later changes and records the tip as a second
parent. It refuses a later change if the fold has a different change to the same
path. It removes reserved Soda paths from the commit tree and index, not from
disk. It reconciles the checkout, then prunes the sidequest.

The origin must still point to the fold or its recognized cleanup commit.
Ambiguous user edits, a conflicting or sparse index, special index flags,
unsafe file types, file-to-directory changes, staged paths that overlap an
affected file, or read-only affected files cause refusal. Unrelated staged
and untracked files stay unchanged. A live
sidequest must be clean and pass its configured finish check. Recovery cannot
bypass that check with `-f`. The origin must have a healthy managed Git
interlock. If requested by the error, run `sd hooks rebind` before recovery.

Before changing the checkout, recovery writes and syncs
`sidequest-finish-recovery-<uuid>.json` in the origin worktree's Git directory.
It contains the previous index bytes, affected file bytes and permissions,
missing parent directories, and before/after commit IDs. A publication failure
restores the checkout and index and reports the backup path. This file is
recovery evidence, not an automatic crash-replay command.

The result includes `recoveredFold` and `recoveryBackup` with the normal finish
receipt. A finished registry entry remains for inspection and repeat invocation.
It keeps the sidequest name reserved until explicit removal. Repeating the
command while the origin remains at the cleanup child returns the same commit.
If cleanup stopped after publishing the commit or removing the stream, the same
command resumes lifecycle cleanup without rewriting the checkout. It refuses
to rewind an origin that moved later or prune a stream that advanced after
publication. A retry has `recoveryBackup: null`; keep the first backup path.
Recovery does not push or change a remote.

---

## Where it forks from

A sidequest always forks off your **current state** — specifically the current
HEAD **commit**. `git worktree add` checks out a commit, so a sidequest does
**not** carry the origin's *uncommitted* edits or pending changelists; those stay
in the origin worktree. Commit or shelve work you want in the sidequest first.

---

## Where it lives

The sidequest directory is `<root>/<name>`, where `<root>` is, in precedence order:

1. the `-l <dir>` flag on `sd sidequest start`;
2. the `sidequest.root` config key (see [`CONFIG.md`](./CONFIG.md));
3. the global default `~/.sd/sidequests/<name>`.

Native `sd` resolves a relative `-l` from the discovered origin worktree root,
including when start runs from a subdirectory.

The default is the global sidequests root, a sibling of the global registry, so a
sidequest is never a checkout nested inside the main worktree and every repo's
sidequests gather in one well-known place.

On Windows, if the resolved root would make the longest tracked repo path exceed
legacy `MAX_PATH`, `sd sidequest start` automatically uses the short root
`<drive>:\s` when that path fits. An explicit `-l` is treated as an exact
placement request; if it is too long, start fails with the measured path length
and a shorter-root hint.

### Windows ReFS copy-on-write

When the resolved sidequest path and an existing clean worktree share a Windows
ReFS volume (such as a Dev Drive), `sd sidequest start` automatically materializes
matching tracked regular files via ReFS block cloning
(`FSCTL_DUPLICATE_EXTENTS_TO_FILE`) instead of inflating them from Git objects.
Files smaller than one ReFS cluster are copied directly to stay metadata-resident,
and any dirty, filtered, symlink, submodule, or failed file falls back to normal
Git checkout. To use ReFS CoW when your repo is on a Dev Drive, place the
sidequest root on the same volume with `sidequest.root` or `-l`.

`sd sidequest start` returns a `cow` object (`active`, `reason`, `clonedFiles`,
`residentFiles`, `emptyFiles`, `fallbackFiles`, optional `clusterSizeBytes`,
`clonedBytes`, `sharedBytes`, `residentBytes`, and optional `donorPath`), and
persists it on the sidequest entry so `sd sidequest list` and
`sd sidequest diagnose` report whether CoW was active.

---

## Running from anywhere ✅

`start` and `finish` are repo-bound: they fork off and fold back the current line
of work, so they build a full repo context and must run inside a repo. But
`list`, `path`, and `abandon` are **global** — they resolve each sidequest from
the global registry and its `repoRoot` backlink, so they work from any directory,
including one that is not a git repo at all:

```bash
cd ~                       # not a repo
sd sidequest list          # lists every sidequest across every repo
sd sidequest path feat     # prints its worktree path
sd sidequest abandon feat  # removes it, reaching back into its origin repo
```

Inside a repo, `list` scopes to that repo's sidequests (the behavior in-repo
callers expect); outside any repo it lists them all. Each `list` record includes
the entry's `repoRoot` so you can tell which repo a sidequest belongs to.

---

## Locating and tracking: `path` and `list` ✅

- **`sd sidequest path <name>`** prints the sidequest's worktree absolute path in
  the JSON envelope. A CLI can't change the parent shell's cwd, so this is the
  `cd` / agent-chaining primitive: `cd "$(sd sidequest path x | jq -r .data[0].path)"`.
- **`sd sidequest list`** reports each sidequest's name,
  path, stream, origin stream, state, tip, **`originAhead`**, **`owner`**, **`lastActivity`**, **`repoRoot`**, **`scope`**, and **`metadata`**.
  `scope` is derived from the listing context: an entry matching the current repo
  identity is `repo-local`, and an entry listed from outside any repo is `global`.
  `originAhead` is the number of commits the origin line has gained since the
  sidequest's fork point. A non-zero `originAhead` tells an agent the origin has
  moved on, so refresh is required before finish can mutate the origin. It is derived on demand from
  `git rev-list <fork-base>..<origin-tip> --count`; no stored state. `owner` is
  assigned once at `sd sidequest start -O <id>`; `lastActivity` is derived on
  read from the sidequest stream tip's committer time (optionally enriched by the
  latest journal event timestamp), with no heartbeat and no stored liveness state.
  Use `sd sidequest list -O <id>` to scope the view or `sd sidequest abandon
  <name> -O <id>` for coordinator-driven reclamation. Run inside a repo it
  scopes to that repo; run outside any repo it lists every sidequest. Bare `sd
  sidequest` with no subcommand prints the subcommand help instead of listing; use
  `sd sidequest list` for the JSON list.

### Opaque metadata bag

soda stores an optional opaque string key/value bag on each sidequest entry for
skills and agency (session refs, host ids). Product code never interprets keys.

| Bound | Value | Notes |
| --- | --- | --- |
| Per-key UTF-8 bytes | 1024 | Provisional A4 default |
| Per-value UTF-8 bytes | 1024 | Provisional A4 default |
| Pair count | 32 | Provisional until measured |
| Total key+value UTF-8 bytes | 16384 | Provisional until measured |

- **Create:** `sd sidequest start <name> -p key=value` (repeatable).
- **Update:** `sd sidequest metadata <name> -p key=value` / `-u key` / `-x`, with optional `-i key=value` CAS. A CAS miss refuses the whole write.
- **Read:** missing `metadata` is an empty bag. Empty bags are not persisted.
- **Clear:** finish/abandon that orphan a husk delete the bag; full prune/reclaim delete the entry (and the bag with it).
- **Registry version:** stays at **2**. Additive field only (migrate-on-read / normalize-on-write). Do not bump the global registry version for this bag.
- **Doctor:** `sd doctor` check `sidequest-metadata` reports `invalid-pair`, `oversized-bag`, and `orphan-bag`. `sd doctor fix` drops offending pairs or clears orphan bags; it never deletes a sidequest entry, worktree, or stream.

Reserved key conventions for AI hosts live in the sd skill, not in soda.

---

## Stream locks and remote permissions

A sidequest lock makes the worktree the authoritative local owner of its stream.
Stream switching remains guarded from the sidequest worktree. For a PR-backed
sidequest, ordinary `sd sync` pulls only the bound source branch and then pushes
the bound review branch; argumentless `sd push` publishes the stored binding,
and argumentless `sd pull` reconciles the stored bound branch. An explicit
`sd pull <target>` is allowed only for the exact recorded PR target from the bound
remote; other pull branches or remotes are rejected before fetch. The target pull
preserves the review binding. A local-only sidequest keeps the local-only rule:
use refresh and finish from its origin workflow rather than remote pull, push, or
sync.

The origin worktree can still list, path, finish, abandon, and refresh the
sidequest. The sidequest's `originAhead` value is the number of commits the
origin line gained since the fork point, so a non-zero value is a signal to
refresh or finish soon rather than to attempt a remote round-trip from the
sidequest.

## Refreshing a sidequest

`sd sidequest refresh [<name>]` brings the origin line into the sidequest before
finish is allowed to touch the origin. It runs from the origin worktree when a
name is supplied, or from inside the sidequest with no name.

Refresh has three common outcomes:

| Status | Meaning | Next |
| --- | --- | --- |
| `up-to-date` | The origin did not advance since the sidequest fork point | Run finish from the origin |
| `refreshed` | Origin changes were absorbed cleanly and the sidequest base was updated | Run finish from the origin |
| `conflicted` | The origin and sidequest changed the same content | Resolve inside the sidequest, then `sd continue` |

When refresh conflicts, the conflict records and marker files are in the
sidequest worktree, not the origin. The origin stays untouched.

```bash
sd sidequest refresh feature-x
cd "$(sd sidequest path feature-x | jq -r .data[0].path)"
sd conflicts -l
sd resolve app.txt -l <id> -i
sd resolve app.txt -u
sd continue
```

After `sd continue`, the sidequest remains active with an updated base. A
resolved refresh can also be landed with `sd submit`; that now completes the
sidequest-level refresh and records `baseSha`, just as `sd continue` did, so the
sidequest no longer reports stale afterwards. A sidequest-finish transaction from
`sd submit` is unchanged in this release. Return to the origin worktree and
finish it.

---

## Folding back: `sd sidequest finish` ✅

`finish` reuses the shared merge engine and runs either from the **origin
worktree** or from **inside the sidequest** itself. Any other worktree is
refused, so a sidequest never folds into the wrong line of work.

The recorded origin selects the destination. A nested sidequest folds into its
recorded parent, not into the main checkout. A registered linked origin takes
priority over a main-branch name alias. If its registered checkout is missing,
finish refuses instead of selecting another checkout.

- With no name, it finishes the **lone sidequest of the current worktree**; name
  the sidequest when more than one exists.
- **From the origin worktree** the fold writes into the checked-out tree. It
  proceeds when the origin worktree's dirt does not overlap the fold footprint
  (the paths the finish merge writes) and blocks when that overlap exists.
- **From inside the sidequest** the fold is a cwd-independent ref-level merge: it
  checks the broad origin-clean precondition before the configured
  `sidequest.finishCheck` gate, so a finish that will be refused for a dirty
  origin is refused immediately. It then builds the merged tree at the object
  level, advances the origin ref by CAS, and then syncs the origin worktree to
  the fold in the same process. It still blocks on any origin dirt to avoid
  resetting over uncommitted work, so rerun from the origin worktree if you want
  to preserve unrelated changes.
- `-n` reports the plan without mutating. A stale plan says to refresh
  before finishing. The plan also reports the resolved `finishCheck` gate
  (`configured`, `mode`, `command`, `cwd`). It does not
  run the check, refresh a stale batch, or change files, refs, indexes, or
  registry state. Named and batch previews include review commands and a `next`
  array of command strings.
- Bare finish refuses stale sidequests before writing to the origin. This is the
  main safety rule: upfront conflicts belong in the sidequest via
  `sd sidequest refresh`, not in the origin checkout.
- It merges `refs/sd/streams/<sidequest>` into the origin's current line — a named
  origin stream, or the attached **default branch** (the common "agent worked off
  main" case). Either way it finalizes a **2-parent merge commit**, so the
  sidequest boundary is preserved in history.
- A **clean** merge finalizes immediately and prunes the sidequest.
- `-d <text>` sets the merge commit subject and body, and the
  `Sidequest-*` trailers stay below a blank line as the durable machine receipt.
  It is refused together with a batch finish (`-O` or `-a`) because one
  authored description cannot describe several independent folds.
- A finish leaves no empty directories behind: the origin worktree keeps only the
  directories the fold's tree still contains. If a fold removes the last file in a
  directory, that emptied directory is removed too, on both the origin-side and
  the from-inside finish paths.
- A conflicted finish is still represented as a transaction and `sd continue`
  runs the same prune path after resolution. In the normal user flow, however,
  stale content conflicts should be found during refresh first.
- Every native finish returns an array of records: a named finish or preview
  contains one record, while batch finish returns its ordered per-sidequest
  records directly (not nested arrays). Successful finish records always use
  `status: "finished"`; the separate `cleanup` field is `pruned` when the
  worktree directory was removed or `orphaned` when cleanup could not remove it
  yet. Finishing from inside always reports `orphaned`, because a process cannot
  delete the directory it is standing in. `commit` names the new fold commit,
  or the current origin commit when the sidequest is already integrated. For a
  new fold, `parents` lists the origin tip followed by the sidequest tip. An
  already-integrated result has empty `parents`. The nested `receipt` mirrors
  those values as `mergeCommit` and `parents`, and includes `reviewCommands`
  targeting that commit. `finishCheck.bypassed` is always a boolean. With a
  configured process-requiring check, native execution remains unsupported;
  `-f` records a bypass and never represents the check as passed.

### Finishing many at once: `-O` and `-a`

For unattended multi-agent operation, `finish` folds a whole batch in one call:

- `sd sidequest finish -a` finishes **every** sidequest in this repo.
- `sd sidequest finish -O <id>` finishes only that owner's sidequests.

Batch finish is deterministic (entries ordered by name) and self-heals co-based
staleness: when folding one sidequest advances the origin, a later sidequest
started from the same base is auto-refreshed onto the advanced origin before it
folds. A clean auto-refresh proceeds to the fold; a **conflicting** auto-refresh
yields a per-item `needs-refresh` receipt and the batch moves on, leaving that
sidequest for you to resolve inside its worktree. A batch never crosses repos.

### Gating the fold on a check

`finish` can require a check to pass before it folds a sidequest into the
origin, so a red or untested tree never lands — the point of running tests
before merge in unattended, multi-agent operation. The gate is the
`sidequest.finishCheck` config, and it is **tri-state**:

| Value | Behavior |
| --- | --- |
| unset / `off` | No gate. This is the default and matches historical behavior. |
| `auto` | Run the detected package-manager test script (for example `npm test`). If no real test script is detected, the gate **skips loudly** rather than failing, so a repo with only a placeholder test never blocks finish. |
| any other value | An explicit command, split on whitespace (for example `cargo xtask ci` or `pytest -q`). |

Set it like any other config:

```bash
sd config set sidequest.finishCheck auto
sd config set sidequest.finishCheck "cargo xtask ci"
sd config unset sidequest.finishCheck   # back to off
```

### Native check boundary

The native core runs the configured command in the registered sidequest
worktree before folding. `auto` selects the detected package manager's real
`scripts.test` command and skips when no real script exists. An explicit
command is tokenized on ECMAScript whitespace. Preview resolves this plan
without executing it. A failed check returns command, exit/timeout state,
duration, and trimmed output tails while retaining the active worktree and
registry entry; the origin and fold metadata remain untouched.

Checks have a 10-minute deadline, except `npm run ci` and `npm run perf-gate`,
which have 30 minutes. Captured stdout/stderr is bounded to 256 MiB. A check
failure includes the last 4,000 UTF-16 units of each nonempty trimmed output
tail. `-f` skips execution and records the bypass; it is not proof of a passing
check.

Where and when the check runs:

- The check runs in the **refreshed sidequest worktree** (where dependencies are
  installed), **after the broad origin-clean precondition passes and before the
  merge commit exists**. A failing check blocks the fold, leaves origin untouched,
  and keeps the sidequest **active** so you can fix it and finish again.
- After the check passes, `finish` re-reads the origin tip and re-checks
  staleness before merging, so an origin that advanced **during** a long check
  run is never silently overwritten.

Bypassing the gate:

- `-f` skips the check for the rare case an operator must fold despite a
  red or unrunnable check. The bypass is **audited**: it records
  `Sidequest-Finish-Check: bypassed via -f` on the merge commit and sets
  `finishCheck.bypassed: true` in the finish result. On unset/`off` there is
  nothing to skip, so no bypass is recorded.

Recommended finish flow:

```bash
sd sidequest finish feature-x -n
sd sidequest refresh feature-x
cd "$(sd sidequest path feature-x | jq -r .data[0].path)"
sd conflicts -l
sd resolve app.txt -u
sd continue
cd <origin-repo>
sd sidequest finish feature-x
```

### Safety guarantees

- **Finish runs from the origin worktree or from inside the sidequest, never
  from an unrelated worktree.** From the origin the merge writes into the
  checked-out tree and uses the same fold-footprint-scoped dirt guard as before:
  it proceeds when the origin worktree's dirt does not overlap the fold footprint
  (the paths the finish merge writes) and blocks when that overlap exists. From
  inside it checks the broad origin-clean precondition before the configured
  `sidequest.finishCheck` gate, then advances the origin ref at the object level
  and syncs the origin worktree to the fold in the same process; it still blocks
  on any origin dirt to avoid resetting over uncommitted work, so rerun from the
  origin worktree if you need to preserve unrelated changes. Any third worktree
  is refused, so a fold never lands on the wrong line of work.
- **Source lease on prune.** Before deleting the sidequest stream ref, `finish`
  compare-and-swaps it to the exact tip it merged. If a still-running agent
  committed more after the merge, the sidequest is **not** pruned and the later
  commits are never stranded.
- **Never prunes unfinished work.** `finish` (and a bare `abandon`) refuse when the
  sidequest has uncommitted files (checked via real `git status` in the sidequest
  worktree, so even raw edits no `sd` command has seen are caught), unresolved
  conflicts, or a merge in progress. `sd sidequest abandon -f` is the explicit
  "discard it anyway" bypass.

### When the worktree directory can't be removed

Removing a sidequest's worktree directory can fail when another process pins it
(on Windows, a CLI whose current directory is inside the sidequest). The fold is
already committed and irreversible by then, so `finish` and `abandon` never roll
back or throw on this. They delete the stream ref, tear down soda's bookkeeping,
best-effort remove the directory, and if the directory survives they mark the
entry `orphaned` (recording the `mergedCommit` for a finished fold). A retried
`finish` on an `orphaned` entry is refused, so the work is never double-merged.

Use `sd sidequest reclaim [<name>]` to reclaim registered orphaned sidequest
worktrees directly. Reclaim uses the same list-like scope as `sd sidequest list`:
inside a repo it targets that repo's registered orphaned sidequests, and outside
a repo it targets every registered orphaned sidequest in the current registry
context. A name narrows the operation to one registered orphaned sidequest; without
a name it considers every registered orphaned sidequest in scope. Reclaim only
acts on entries that are still registered and orphaned; it reports each target as
`removed` (directory deleted), `retained` (directory still present), or `skipped`
(not a registered orphaned sidequest in scope). If any entries are `retained`, the
command exits non-zero so you can inspect them and retry after the pin is gone.

If the directory is pinned, leave the pinned sidequest directory alone first; once
the pin is gone, rerun `sd sidequest reclaim <name>` for that entry. `sd doctor fix` remains the repo-scoped audit for unregistered stray directories under the
configured sidequest root: it does not take the place of reclaim for registered
orphaned sidequests, and it does not promise exhaustive filesystem cleanup.

### Finishing a heavy worktree

A clean finish from the origin removes the sidequest's worktree directory
synchronously, so its wall time scales with the number of files in that
directory. A sidequest carrying a large `node_modules` (tens of thousands of
files) adds a few seconds of pure filesystem removal on Windows — roughly 7s for
30k files over a ~4s baseline in local measurement. This is operating-system
removal cost, not merge cost. To return immediately on a heavy worktree, finish
**from inside** the sidequest: the fold advances the origin ref right away and
reports `orphaned`, and the directory can be reclaimed later with
`sd sidequest reclaim` or the next `sd sidequest start`.

---

## Native diagnostic evidence

`sd sidequest diagnose [<name>]` reads the actual stream tip, recorded origin
ref, and Git merge base from the shared repository. It does not require a
parent sidequest registry entry or change repository state.

In native diagnostic output, `originAhead` is a boolean: the origin has commits
that are not reachable from the recorded base. `staleBase` is true when the
origin tip moved or the actual merge base differs from the recorded base.
This readiness rule is broader than the legacy Node merge-base-only flag
because native finish requires the origin to match the recorded base.
The recommendation distinguishes refresh from recovery.

`evidenceStatus: "unavailable"` and `evidenceError` report missing or invalid Git
evidence. In that case, tips and readiness flags are unknown (`null`), not
healthy `false` defaults. Check the error before finish or recovery.

## Reviewing and inspecting finished sidequests

- Preview the fold-back before you land a sidequest:
  `sd sidequest finish <name> -n`
  This exposes the stream preview commands that show what would be folded back.
- Review active sidequests with:
  `sd sidequest review <name>`
- A successful finish emits a commit-specific receipt. The receipt names the merge
  commit that completed the fold.
- After finish, the merge commit is the single source of truth. Review it with:
  `sd diff -c <mergeCommit>`
  `sd vdiff -c <mergeCommit>`
  `sd sidequest inspect <mergeCommit>`
- `sd sidequest history` lists recently finished sidequests from the finish
  receipts' commit trailers.
- `sd sidequest inspect <mergeCommit|name>` inspects a finished sidequest by merge
  commit or by sidequest name.

## Command summary

| Command | What it does |
| --- | --- |
| `sd sidequest start <name> [-l <dir>] [-e <stream>]` | Fork a local stream off the current state, or reuse a PR-bound stream with `-e`, and check it out as a linked worktree. Returns the worktree `path`. |
| `sd sidequest list` | List sidequests (name, path, stream, origin stream, state, tip, originAhead, repoRoot, scope). Runs from anywhere; outside a repo it lists all. |
| `sd sidequest finish [<name>] [-n] [-f] [-O <id>] [-a] [-d <text>]` | Preview or finish a local-only sidequest from its origin worktree or from inside the sidequest. Published PR-backed sidequests cannot finish locally. Bare finish refuses stale sidequests until refresh has updated the sidequest base, and runs the `sidequest.finishCheck` gate (if configured) before folding. `-f` skips the gate and records the bypass on the merge commit. `-d <text>` sets the merge subject and body; the `Sidequest-*` trailers remain below a blank line as the durable machine receipt, and it is refused with a batch finish. `-o <id>` / `-a` finish a whole batch, auto-refreshing co-based sidequests. |
| `sd sidequest refresh [<name>]` | Bring origin changes into the sidequest. Conflicts are recorded inside the sidequest worktree for `sd conflicts`, `sd resolve`, and `sd continue`. |
| `sd sidequest status <name>` | Show whether the sidequest is PR-backed plus its local tip, remote tip, drift, remote binding, and PR anchors. |
| `sd sync` (inside a bound PR-backed sidequest) | Pull only the bound source branch and then publish the bound review branch; explicit recorded-target pulls remain separate. |
| `sd sidequest close <name>` | Retire a clean PR-backed sidequest after the review completes. |
| `sd sidequest diagnose [<name>]` / `sd sidequest recover <name> -t <sha>` | Inspect sidequest health or restore a sidequest stream and worktree to a known-good commit. |
| `sd sidequest review [<name>]` | Review an active sidequest, or review the named sidequest if more than one exists. |
| `sd sidequest history` | List recently finished sidequests from the finish receipts' commit trailers. |
| `sd sidequest inspect <mergeCommit|name>` | Inspect a finished sidequest by merge commit or by sidequest name. |
| `sd sidequest abandon <name> [-f]` | Remove a sidequest without finishing it. `-f` discards uncommitted work. Runs from anywhere. |
| `sd sidequest reclaim [<name>]` | Reclaim a registered orphaned sidequest worktree. With a name it targets one entry; without a name it considers every registered orphaned sidequest in the current list-like scope and reports `removed`, `retained`, or `skipped`. |
| `sd sidequest path <name>` | Print the sidequest's worktree absolute path (for `cd` / scripting). Runs from anywhere. |

---

## Troubleshooting

### `finish` says the sidequest must be refreshed

The origin advanced after the sidequest started. This is intentional protection.
Run:

```bash
sd sidequest refresh <name>
```

Resolve any conflicts inside the sidequest worktree, then run finish again from
the origin.

### Refresh reports `conflicted`

Run conflict commands from the sidequest path:

```bash
sd sidequest path <name>
cd <that-path>
sd conflicts -l
sd resolve <path> [-l <id>] -u|-i|-r base
sd continue
```

Then return to the origin worktree and run `sd sidequest finish <name>`.

### You want to abandon a conflicted refresh

From the sidequest worktree:

```bash
sd abort
```

This restores the sidequest to the pre-refresh state and leaves the origin
untouched.

### `finish` refuses from this worktree

Finish runs from the sidequest's origin worktree or from inside the sidequest
itself; any other worktree is refused so the fold never lands on the wrong line.
Run it from the origin, or from inside the sidequest:

```bash
cd <origin-repo>          # or: cd "$(sd sidequest path <name> | jq -r .data[0].path)"
sd sidequest finish <name>
```

### The sidequest has uncommitted work

Finish and plain abandon refuse uncommitted sidequest work. Either submit or
revert inside the sidequest, or explicitly discard the sidequest:

```bash
sd sidequest abandon <name> -f
```

### The sidequest directory remains after finish

Another process may have pinned the directory. The fold-back is already
committed, so soda records an orphaned directory instead of rolling back. If the
sidequest entry is still registered and orphaned, reclaim it directly:

```bash
sd sidequest reclaim <name>
```

If the directory is pinned, leave that pinned sidequest directory alone first; once
the pin is gone, rerun the reclaim command. `sd doctor fix` remains the
repo-scoped audit for unregistered stray directories under the configured
sidequest root, so it is for the repo-wide sweep of directories that are not
backed by a registered sidequest entry.

### Do not land sidequests with raw git

Do not use raw `git cherry-pick`, `git merge`, manual ref deletion, or manual
worktree removal to finish a sidequest. Those paths bypass soda's registry,
conflict transactions, source lease, and prune cleanup.

All output is the standard JSON envelope (`{ ok, command, data }`).

---

## What soda deliberately does NOT borrow from jj

- **No `update-stale` machinery.** jj needs it because any workspace can rewrite
  another's working-copy commit. A sidequest owns a dedicated stream ref, and
  soda's D8 lazy drift reconcile plus the carry-journal already cover the realistic
  failure modes for the 1:1 model. `originAhead` surfaces origin drift without a
  second consistency system.
- **No separate "forget vs delete".** Disposable-by-default is the point; `abandon`
  removes the worktree and the ref in one step, with the `-f` rail for dirty state.

---

## Related workflow

Sidequests make "every agent task runs in an isolated, foldable workspace" the
default agent loop: parallel agents each get their own sidequest over one shared
object store; an abandoned attempt is an `abandon`, a finished one is a `finish`.
Each fold runs through the content-addressed conflict cache, so resolutions
accumulate as reusable capital. The working tree of every sidequest stays a valid
git repo, and no remote is ever required to fold work home.
