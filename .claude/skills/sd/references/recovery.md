# sd-only recovery cookbook

Use this when a sidequest fold left an origin worktree behind its current HEAD
or when `sd recovery scan` reports a `stale-checkout-marker`. Stay on sd-native
commands for the operator flow. Do not hand-edit `.sd/worktrees/*/state.json`.

## 1. Scan

Run:

```text
sd recovery scan
```

Read `data.staleCheckouts[]`. Each record names the worktree, the stale `from`
commit, the fold target `to`, and the action. Sidequest husks, shelves, and carry
journals still appear in the same scan so you can separate marker repair from
ordinary recoverable state.

## 2. Check repo health

Run:

```text
sd doctor
```

For stale checkout markers, doctor reports a `semantic-recovery` issue with
`issueKind: "stale-checkout-marker"` and an action. If the output recommends the
general repair path, run:

```text
sd doctor --fix
```

`sd doctor --fix` repairs stale checkout markers through the same guarded
refresh path as `sd recovery fix`.

## 3. Repair the marker directly

Run:

```text
sd recovery fix
```

The result reports `{ op, worktree, refreshed, from, to }`. `refreshed: true`
means the worktree was reset to the fold target and the marker was cleared.
`refreshed: false` means there was no applicable marker in the current worktree.

Implementation invariant: reset the worktree to `to` first, then clear the
marker. Clearing first can leave a stale checkout with no durable recovery cue.
If genuine uncommitted work is present, the repair fails loud and keeps the
marker so the user can commit or revert that work before retrying.

## 4. Verify

Run:

```text
sd recovery scan
sd opened
sd status
```

The good state is: no stale checkout marker for the repaired worktree, no
opened changelist created by the stale checkout, and a clean status against the
current HEAD.
