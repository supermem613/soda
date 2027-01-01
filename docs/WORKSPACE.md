# Workspace layout, drift handling, and Git coexistence

Soda keeps the working tree as an ordinary Git repository. Every piece of state that Git cannot express lives inside one gitignored `.sd/` directory next to the common `.git` directory.

## Adoption boundary

`.sd/` is created through one shared primitive (`workspace_init::initialize_or_adopt`), reached only from:

- `sd init`
- `sd clone`
- `sd connect`
- `sd doctor fix`

Every other repository-scoped command requires an adopted workspace and fails loudly with guidance to run `sd init`. The sole exception is `sd status`, which returns a read-only Git snapshot marked `"initialized": false` without writing `.sd/`.

Soda initializes Git in place, so the Git directory stays `<repo>/.git` and the workspace stays `<repo>/.sd`, even when the target directory already contains files.

## Directory layout

```text
<repo>/.sd/
  config.json            # Repo-local Soda settings (overrides ~/.sd/config.json)
  meta.json              # Clone prefix, origin URL, first commit SHA, timestamps
  repo-id                # Durable per-clone UUID (see REPO-IDENTITY.md)
  streams.json           # schemaVersion 3: active stream and explicit remote bindings
  cl-counter             # Monotonically incrementing pending changelist number
  git-hooks/             # Managed hooks guarding raw git commit and git push
  perf/                  # Optional JSON perf-breakdown traces (when sd dev perf is on)
  shelves/<id>.dpk       # Immutable DPK archive per shelf (no git stash or hidden refs)
  worktrees/<wt>/
    pending.json         # Named pending changelists (default + numbered)
    state.json           # Last known HEAD for lazy drift reconciliation
    scratch.idx          # Temporary GIT_INDEX_FILE used during submit (never reused)
```

`.sd/` sits beside the **common** `.git` directory. Linked worktrees share one `.sd/` workspace and one `repo-id` while keeping per-worktree pending changelists and drift state isolated under `worktrees/<wt>/`.

During adoption, Soda adds `/.sd/` to the common `.git/info/exclude` file rather than the shared `.gitignore`, so teammates are never forced to adopt Soda.

## Raw-Git coexistence and hooks

Soda writes no commits, refs, or trailers until `sd submit` runs. On adoption, Soda points `core.hooksPath` at `.sd/git-hooks` so raw `git commit` and `git push` fail with machine-readable guidance pointing back to `sd submit` and `sd push`. Read-only Git inspection continues to work normally.

- Original hook files remain in place and are dispatched when a trusted Soda call runs.
- If another tool overwrites `core.hooksPath`, `sd doctor` and `sd hooks status` report contention, and the next context-building `sd` command re-points the managed path.
- Repository lifecycle hooks (`post-merge` and `post-checkout`) run once at the corresponding verb boundary (`sd pull` / `sd sync` fast-forward and `sd stream create` / `sd stream switch` moves) only when `HEAD` moved, with Git-parity arguments and captured JSON output under `data.hooks[]`. Pass `-k` to skip them for one command.
- Run `sd uninit` to cleanly remove `.sd/` and restore the prior `core.hooksPath` when its generation still matches. Deleting `.sd/` manually leaves a stale `core.hooksPath` in Git config.
- `git clean -fd` leaves `.sd/` intact, while `git clean -fdx` or `-X` removes ignored directories including `.sd/`.

See [`GIT-INTERLOCK.md`](./GIT-INTERLOCK.md) for the full hook coexistence and lifecycle contract, and [`REPO-IDENTITY.md`](./REPO-IDENTITY.md) for workspace filesystem parity invariants.

## Doctor and repair boundaries

`sd doctor` cross-checks `.sd/` metadata against live Git state for the repository path, origin URL, first commit SHA, stream identity, hook path, per-worktree ledgers, sidequest registry entries, and pending-state schemas.

`sd doctor fix` repairs each finding, so the repository works afterwards. The files in the worktree do not change, except a file that an abort of an unreadable merge restores.

- It repairs a damaged, empty, missing, or newer state file in this order: from Git, from the newest valid undo snapshot, and then with a new file. Each replaced file goes to `.sd/damaged-state/<id>` first, and the record names that folder in `backup`.
- It repairs a damaged Git `HEAD`, `config`, `packed-refs`, reference, or index. If Git lost objects of the current commit, it makes them again from the files in the worktree.
- It closes a merge whose records no command can read. See [`CONFLICTS.md`](./CONFLICTS.md#abort-with-unreadable-records).
- It connects a sidequest folder with files to the repository again. If the folder is gone, it removes the sidequest from the list and keeps the stream.
- It rebuilds the managed Git hooks. Your own hooks stay active behind them.
- It moves unknown entries in `.sd/` to `.sd/damaged-state`. Link targets stay intact.
- It reclaims verified orphan worktree ledgers and verified merged sidequest residue. A merged sidequest that still has data becomes active again.
- It upgrades older pending state and undo data. See [`JOURNAL.md`](./JOURNAL.md#undo-storage).

Three states stay, because a repair would destroy work or is impossible:

- A lock of a live process, or a new lock without an owner. See `doctor.indexLockStaleHours` in [`CONFIG.md`](./CONFIG.md).
- Two paths in Git that differ only in case. The record gives the command to choose one.
- A Git object that exists nowhere in this clone. The record names each file that is lost.

`sd doctor -w <directory>` checks each sd repository below a directory, at any depth, and `sd doctor fix -w <directory>` repairs them one at a time. A failure in one repository does not stop the others. The search skips hidden directories, links, and `node_modules`, and does not look inside a repository that it found.

For `default`-stream structural recovery, use `sd repair`.

## HEAD drift handling and lazy reconciliation

Because Soda does not lock `.git/HEAD`, external tools (VS Code, raw `git`, or IDE plugins) can move `HEAD` at any time. Every `sd` invocation performs one cheap check: read `.git/HEAD` from disk and compare it to `state.lastKnownHEAD`. When equal, no extra work runs.

When `HEAD` has changed, Soda runs lazy reconciliation and updates `state.lastKnownHEAD`:

- **Benign fast-forward advances** reconcile silently. The workspace refreshes and opened changelists stay active.
- **Risky moves** (rewind to an earlier commit, sideways jump onto a divergent branch, or unborn `HEAD`) write a one-line `soda:` warning to stderr so developers and agents inspect `sd opened` before submitting.
- **Removed owned files** stay recorded as whole-file deletions with their changelist, type, and revision preserved and prior text-chunk assignments cleared. `sd opened` never silently restores a deleted file. Run `sd revert -c <cl> <path>` to restore it explicitly.
- **Canonical path checks on submit** verify staged changes against canonical Git paths before committing. A refused submit leaves existing staged contents untouched.

## Configuration hierarchy

Profile-wide settings live in `~/.sd/config.json` and repo-local overrides live in `<repo>/.sd/config.json`. Effective config resolves in order: built-in defaults, profile config, workspace config, and CLI flags. Missing identity values can bootstrap from Git config for compatibility, and Soda config becomes authoritative once set.

Use `sd config set push.blocked true` to block pushes, sync, and publishing repairs across every worktree and sidequest in a repo (no force bypass). Use `sd config set commit.blocked true` to block every Soda-created commit across the repo. See [`CONFIG.md`](./CONFIG.md) for all keys and scopes.
