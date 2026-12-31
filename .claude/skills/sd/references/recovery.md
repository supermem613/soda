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
sd doctor fix                                   # repair every finding; replaced files go to .sd/damaged-state
sd doctor fix -p <hook-dir> -o <backup.zip>     # rebuild managed hooks from an explicit fresh user-hook baseline
```

What `sd doctor` checks and `sd doctor fix` repairs:

- **Damaged, missing, or newer files** (`damaged-state`): state files, Git
  `HEAD`, `config`, `packed-refs`, references, and lost objects. Repaired from Git,
  then from undo snapshots, else a clean file. `detail` names what was lost and
  `backup` names the folder with the replaced files. Tell the user about both.
- **Unreadable conflict records**: closes the operation as `sd abort` does. A
  readable conflict stays open.
- **Stale checkout markers** (`semantic-recovery` / `stale-checkout-marker`):
  repaired via the same guarded refresh path as `sd recovery fix`.
- **Managed hooks**: rebuilds missing or damaged hooks and keeps the user's own hooks active;
  use `-p <dir> -o <backup>` when an explicit fresh baseline is needed, or
  `sd hooks rebind -o <backup>` after copying a checkout.
- **Orphaned sidequest worktrees**: reclaims directories left behind after
  inside-sidequest finish.
- **Broken sidequests**: connects a folder with files again. Without a folder, it
  removes the registry entry and keeps the stream.
- **Git lock files** (`index.lock`, `HEAD.lock`, `config.lock`,
  `packed-refs.lock`, and every ref lock): one rule for all. A lock of a dead
  Soda process goes at once. A lock without a live owner goes after 5 minutes on
  Windows, if no process has the file open, and after 24 hours on other
  platforms, which cannot prove that. `doctor.indexLockStaleHours` replaces
  both limits. A lock of a live Soda process always stays, and `doctor` names
  the process.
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

