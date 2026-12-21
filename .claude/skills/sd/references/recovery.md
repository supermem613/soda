# sd-only recovery cookbook

Stay on sd-native recovery commands. Do not hand-edit `.sd/worktrees/*/state.json`
or manually prune `.git/worktrees/*`.

## 1. Scan recoverable state (`sd recovery scan`)

```text
sd recovery scan     # alias: `sd recovery`
```

Inspect every category returned in one pass:

- `data.staleCheckouts[]`: worktrees left behind their folded `HEAD`
  (`stale-checkout-marker`), naming the worktree, stale `from` commit, fold
  target `to`, and recommended action.
- Sidequest husks, orphaned worktrees, shelves, carry journals, and incomplete
  unsubmit transactions (each with its recovery ref).

## 2. Check and repair repo health (`sd doctor`, `sd doctor fix`)

```text
sd doctor                                       # read-only health check (never mutates or auto-reconciles hooks)
sd doctor fix                                   # repair stale checkout markers, hooks, orphaned worktrees, stale index.lock, undo residue
sd doctor fix -p <hook-dir> -o <backup.zip>     # rebuild managed hooks from an explicit fresh user-hook baseline
```

What `sd doctor` checks and `sd doctor fix` repairs:

- **Stale checkout markers** (`semantic-recovery` / `stale-checkout-marker`):
  repaired via the same guarded refresh path as `sd recovery fix`.
- **Managed hooks**: restores missing hook files or rebinds intact moved repos;
  use `-p <dir> -o <backup>` when an explicit fresh baseline is needed, or
  `sd hooks rebind -o <backup>` after copying a checkout.
- **Orphaned sidequest worktrees**: reclaims directories left behind after
  inside-sidequest finish.
- **Interrupted sidequest abandon**: clears the stale registry entry when its
  unregistered profile directory is empty or already gone. The stream and
  pending ledger are kept. Directories with files or native registrations remain
  for inspection.
- **Stale `.git/index.lock`**: flagged/removed only when older than
  `doctor.indexLockStaleHours` (default 24h).
- **Reference locks**: reports private `HEAD.lock` and the current branch or
  named-stream lock, including shared refs in linked worktrees. On Windows,
  `doctor fix` can recover an empty regular reference lock older than
  `doctor.indexLockStaleHours` only after exclusive-handle verification.
  File identity and last-write time must remain unchanged. Live Soda owners,
  other-host owners, open handles, recent locks, nonempty files, and redirected
  paths prevent recovery. Anonymous locks remain intact on other platforms.
- **Undo storage hygiene**: reclaims grace-expired unreachable undo snapshots
  and temp files under the reclamation lease (reports `reclaimedBytes`).
- **Interlock bypasses**: reports when `sd dev git-interlock disable` is active.
- `sd doctor` never retargets a valid mismatched soda stream bind.

## 3. Repair a stale checkout marker directly (`sd recovery fix`)

```text
sd recovery fix
```

Returns `{ op, worktree, refreshed, from, to }`:

- `refreshed: true`: the worktree was reset to `to` and the marker cleared.
- `refreshed: false`: no applicable marker in the current worktree.

Invariant: reset the worktree to `to` first, then clear the marker. If genuine
uncommitted work is present, `sd recovery fix` fails loudly and keeps the marker
so you can commit, pack, or revert that work before retrying.

## 4. Export and import workspace state archives (`sd recovery export`, `sd recovery import`)

Back up or restore pending work, commits, and metadata within the same
repository:

```text
sd recovery export -o <archive.zip>     # write a versioned state recovery archive
sd recovery import -i <archive.zip>     # restore from an archive (including `sd pull -f` backups)
```

For `sd pull -f` backups, restore from the **same repo** on the **same clean
stream** while the archive and its Git recovery refs remain in this repository
(the ZIP is not a portable copy of Git objects).

## 5. Other targeted recovery commands

| Scenario | Command |
| --- | --- |
| Incomplete `sd unsubmit` transaction | Inspect ref from `sd recovery scan`, then re-run `sd unsubmit` to resume |
| Diverged `default` stream | `sd repair -n`, then `sd repair` (or `sd repair -p` to publish) |
| Broken sidequest worktree | `sd sidequest diagnose <name>`, then `sd sidequest recover <name> -t <known-good-tip>` |
| Reclaim orphaned sidequest directories | `sd sidequest reclaim [name]` |
| Undo a local `sd` command | `sd journal undoable`, then `sd undo -n <eventId>` / `sd undo <eventId>` |
| Copied checkout hook provenance | `sd hooks status`, then `sd hooks rebind -o <external-backup>` |
| Share a diagnostic bundle | `sd report create` and `sd report inspect <zip>` |

## 6. Verify clean recovery

```text
sd recovery scan
sd opened
sd status
```

Good state: no stale checkout marker for the repaired worktree, no stray opened
CL created by a stale checkout, and a clean `sd status` against current `HEAD`.

