# Conflict workflow (`sd conflicts`, `sd resolve`, `sd continue`, `sd abort`)

Soda uses one uniform conflict transaction loop across `sd pull`, `sd sync`,
`sd merge`, `sd sidequest refresh`, and `sd shelf restore`:

```text
<operation>                             # stops on conflict and opens a transaction
sd conflicts                            # list conflicted files and active transaction
sd conflicts -l                         # include per-chunk IDs, sides, and previews
sd resolve <path> -r mine|other|base          # resolve whole file by side
sd resolve <path> -l <id> -r mine|other|base  # resolve one chunk by side
sd resolve <path> -l <id> -r <ref>      # resolve one chunk by ref
sd resolve <dependent-path>             # accept reviewed edits in another merge-touched file
sd continue                             # finalize the active transaction
```

To cancel the transaction and restore the pre-transaction worktree, index, refs,
and pending state while keeping the source of work alive:

```text
sd abort
```

`sd abort` and `sd doctor fix` also clear records that no command can read (older `sd`
or damaged). They save them in the `backup` folder that the result names. If `check` lists files,
they did not change: look at each one before you submit.

Do not hand-edit conflict markers and run `git add` or `git commit`; resolve
through `sd resolve` and finalize through `sd continue` so soda's rerere cache
and transaction ledger stay consistent.

## Transaction matrix

The default rebase of `sd pull` and `sd sync` on `default` opens no transaction: a
conflict changes nothing. Use `-M merge` with the same command to resolve it here.

| Operation | Conflict worktree | On `sd continue` | On `sd abort` |
| --- | --- | --- | --- |
| `sd pull -M merge` / named-stream `sd pull` / `sd pull <target>` | Current worktree | Commits merge on current stream | Restores pre-pull state |
| `sd sync -M merge` / named-stream `sd sync` | Current worktree | Commits merge; does **not** publish (`published: false`). Check the result, then run the command in `next` (`sd push`) | Restores pre-sync state |
| `sd merge <stream>` | Current worktree | Commits two-parent merge (`sd merge continue` is an alias) | Restores pre-merge state (`sd merge abort` is an alias) |
| `sd sidequest refresh <name>` (rebase) | Sidequest worktree | Replays the remaining commits. Repeat the resolve loop if another commit conflicts. | Restores the original child before the new tip is published; origin untouched |
| `sd sidequest refresh <name>` (merge) | Sidequest worktree | Updates sidequest base; sidequest stays active for `sd sidequest finish` | Restores pre-refresh sidequest; origin untouched |
| `sd shelf restore` | Current worktree | Writes resolved edits into target pending CL | Restores pre-restore state; shelf stays intact |

## The sides: mine, other, base

| Side | Meaning |
| --- | --- |
| `mine` | Your work: your commits, pending edits, shelf, or sidequest commits |
| `other` | What it is combined with: remote commits, the named stream, the sidequest origin, or `HEAD` for a shelf |
| `base` | Common ancestor |

The names mean the same in every operation. In a **rebase refresh**, `mine` is still
the sidequest commit, `other` is the origin plus the commits already replayed, and
`base` is the parent of the sidequest commit. The `advice` of `sd conflicts -l` names
the source of each side. `-r` also accepts the revision that names a side.
`sd resolve` takes one concrete repository file path (no globs or `...`).
Bare `sd resolve <path>` can also accept a reviewed non-conflict file touched by
the active merge. Continuation commits accepted merge edits and retains unrelated
staged and working edits uncommitted. Dependent acceptance upgrades merge
transaction metadata to version 3, which older executables reject.

## Related workflows

- Stream merges and ancestry recording: `references/merge.md`
- Refresh-first sidequest finish: [Sidequest finish workflow](sidequest/finish.md)
- PR target pull on a bound sidequest: [Sidequest target-pull workflow](sidequest/target-pull.md)

