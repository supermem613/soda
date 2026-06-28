# Sidequests: disposable worktrees that fold back locally

A **sidequest** is a named, disposable git **linked worktree** bound 1:1 to a
[stream](./STREAMS.md): an isolated unit of work an agent (or you) **starts**,
builds in its own directory, then **finishes** — folding the work back into the
origin **local** repo with no remote — or **abandons**. It is soda's answer to
"send the agent off to do a contained task, then bring it home or throw it away."

Status is marked inline: ✅ shipped today.

---

## The one-paragraph mental model

`sd sidequest start feature-x` forks a stream off your **current state** and
checks it out in a **separate directory**. You (or an agent) work there with the
normal `sd` loop — edit, `sd submit` — building commits on the sidequest stream.
When the work is done, `sd sidequest finish feature-x`, run from the origin
worktree, merges the sidequest stream back into its origin stream (or the default
branch) as a **2-parent merge commit**, then removes the worktree, the stream ref,
and the sidequest's workspace state. Nothing touches a remote.

---

## Why sidequests exist (and why "sidequest", not "workspace")

soda is built for coding agents. The cleanest agent loop is: spin up an isolated
workspace, let the agent build a feature without disturbing the main checkout, then
fold the finished work back in one clean step — or throw the whole attempt away.

jj/jujutsu has "workspaces" (`jj workspace add`/`forget`) — but a jj workspace is a
**neutral** parallel checkout: it has no "finish" step, because every workspace's
commits already live in jj's shared store, so you integrate with ordinary history
ops. soda's concept is the opposite: it has a real **lifecycle** with terminal
states — `finish` performs an actual merge and `abandon`/`finish` delete the
sidequest's stream ref. A lifecycle wants lifecycle verbs, so soda names it a
**sidequest** with **start / finish / abandon**, not a place-noun.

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

---

## Lifecycle walkthrough ✅

```bash
# On main (the default stream). Fork a sidequest at the current HEAD.
sd sidequest start feature-x
# -> creates refs/sd/streams/feature-x at HEAD,
#    git worktree add --detach <root>/feature-x,
#    registers the sidequest. The JSON "path" is where it lives.

# Work in the sidequest dir (a separate checkout). soda's CLI cannot move your
# shell, so cd there yourself; an agent just uses the returned path as its cwd.
# 'sd sidequest path feature-x' prints the path for scripting.
cd "$(sd sidequest path feature-x | jq -r .data[0].path)"
# ...edit files; soda auto-discovers them...
sd submit -d "first step"      # commits onto refs/sd/streams/feature-x

# Fold the finished work back into the origin LOCAL repo. Run this from the
# ORIGIN worktree (the one you started the sidequest from), not inside it.
cd <origin-repo>
sd sidequest finish feature-x  # or just 'sd sidequest finish' if it's the only one
# -> 2-parent merge commit on the origin (main, or a named origin stream),
#    no remote touched, then prunes the worktree + stream ref + state.

sd sidequest                   # list sidequests (with origin drift, see below)
sd sidequest abandon feature-x # remove a sidequest WITHOUT finishing (-f to force)
```

What you **never** typed: `git worktree add`, `git worktree remove`,
`git merge`, or any remote command.

---

## Where it forks from

A sidequest always forks off your **current state** — specifically the current
HEAD **commit**. `git worktree add` checks out a commit, so a sidequest does
**not** carry the origin's *uncommitted* edits or pending changelists; those stay
in the origin worktree. Commit or shelve work you want in the sidequest first.

---

## Where it lives

The sidequest directory is `<root>/<name>`, where `<root>` is, in precedence order:

1. the `--root <dir>` flag on `sd sidequest start`;
2. the `sidequest.root` config key (see [`CONFIG.md`](./CONFIG.md));
3. the global default `~/.sd/sidequests/<name>`.

The default is the global sidequests root, a sibling of the global registry, so a
sidequest is never a checkout nested inside the main worktree and every repo's
sidequests gather in one well-known place.

---

## Running from anywhere ✅

`start` and `finish` are repo-bound: they fork off and fold back the current line
of work, so they build a full repo context and must run inside a repo. But
`list`, `path`, and `abandon` are **global** — they resolve each sidequest from
the global registry and its `repoRoot` backlink, so they work from any directory,
including one that is not a git repo at all:

```bash
cd ~                       # not a repo
sd sidequest               # lists every sidequest across every repo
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
- **`sd sidequest list`** (or bare `sd sidequest`) reports each sidequest's name,
  path, stream, origin stream, state, tip, **`originAhead`**, and **`repoRoot`**.
  `originAhead` is the number of commits the origin line has gained since the
  sidequest's fork point. A non-zero `originAhead` tells an agent the origin has
  moved on, so it can choose to finish now (the merge engine handles the
  divergence) or rebase early. It is derived on demand from
  `git rev-list <fork-base>..<origin-tip> --count`; no stored state. Run inside a
  repo it scopes to that repo; run outside any repo it lists every sidequest.

---

## Stream locks and remote blocking

A sidequest holds the sidequest stream as a local-only lock while the sidequest is
active. That lock makes the sidequest the authoritative local owner of that line
of work. While the lock is active, `sd pull`, `sd push`, and `sd sync` run from
the sidequest worktree are blocked and report that remote work is not allowed
from this sidequest; they do not mutate the stream or remote state.

The origin worktree can still list, path, finish, abandon, and refresh the
sidequest. The sidequest's `originAhead` value is the number of commits the
origin line gained since the fork point, so a non-zero value is a signal to
refresh or finish soon rather than to attempt a remote round-trip from the
sidequest.

## Refreshing a sidequest

`sd sidequest refresh [<name>]` re-checks the sidequest's stream state against its
origin and updates the sidequest metadata, including `originAhead` and the
current tip. A clean refresh succeeds without changing the sidequest's worktree
or stream state; it simply reports the latest status.

If the refresh would need to apply a conflicting stream update, or the sidequest
is already in a conflicted or unsafe state, refresh aborts and reports the
conflict details instead of forcing a merge. The sidequest stays intact so the
caller can inspect the conflict, resolve it, or abandon the sidequest.

---

## Folding back: `sd sidequest finish` ✅

`finish` runs from the **origin worktree** and reuses the shared merge engine:

- With no name, it finishes the **lone sidequest of the current worktree**; name
  the sidequest when more than one exists.
- It merges `refs/sd/streams/<sidequest>` into the origin's current line — a named
  origin stream, or the attached **default branch** (the common "agent worked off
  main" case). Either way it finalizes a **2-parent merge commit**, so the
  sidequest boundary is preserved in history.
- A **clean** merge finalizes immediately and prunes the sidequest.
- A **conflicted** merge records structured conflicts and stops: the sidequest
  stays alive and is marked `finishing`. Resolve in the origin worktree
  (`sd conflicts`, `sd resolve <file>`), run `sd submit` to finalize the 2-parent
  commit, then `sd sidequest abandon <name>` to clean up.

### Safety guarantees

- **Finish runs from the origin, never from inside the sidequest.** Finalizing a
  merge repoints the current worktree's HEAD; finishing from inside would advance
  the sidequest and leave the origin stale. Finish also refuses from any worktree
  other than the one that started the sidequest.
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

Orphaned husks are reclaimed automatically: the next `sd sidequest start` sweeps
this workspace's `orphaned` entries first, and `sd doctor --fix` scans the whole
sidequest root and reclaims any directory not backed by a live sidequest.

---

## Command summary

| Command | What it does |
| --- | --- |
| `sd sidequest start <name> [--root <dir>]` | Fork a stream off the current state and check it out as a linked worktree. Returns the worktree `path`. |
| `sd sidequest` / `sd sidequest list` | List sidequests (name, path, stream, origin stream, state, tip, originAhead, repoRoot). Runs from anywhere; outside a repo it lists all. |
| `sd sidequest finish [<name>]` | Merge the sidequest stream back into its origin as a 2-parent commit (no remote), then prune. No name = the lone sidequest of this worktree. Runs inside the origin repo. |
| `sd sidequest refresh [<name>]` | Refresh the sidequest's stream state and metadata; a clean refresh reports the latest tip/originAhead, while a conflicted or unsafe refresh aborts and reports the conflict instead of mutating state. |
| `sd sidequest abandon <name> [-f]` | Remove a sidequest without finishing it. `-f` discards uncommitted work. Runs from anywhere. |
| `sd sidequest path <name>` | Print the sidequest's worktree absolute path (for `cd` / scripting). Runs from anywhere. |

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

## How this serves the north star

Sidequests make "every agent task runs in an isolated, foldable workspace" the
default agent loop: parallel agents each get their own sidequest over one shared
object store; an abandoned attempt is an `abandon`, a finished one is a `finish`.
Each fold runs through the content-addressed conflict cache, so resolutions
accumulate as reusable capital. The working tree of every sidequest stays a valid
git repo, and no remote is ever required to fold work home.
