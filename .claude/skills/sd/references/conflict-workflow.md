# Conflict workflow (`sd conflicts`, `sd resolve`, `sd continue`, `sd abort`)

Soda uses one uniform conflict transaction loop across `sd pull`, `sd sync`,
`sd merge`, `sd sidequest refresh`, and `sd shelf restore`:

```text
<operation>                             # stops on conflict and opens a transaction
sd conflicts                            # list conflicted files and active transaction
sd conflicts -l                         # include per-chunk IDs, sides, and previews
sd resolve <path> -u|-i|-r base              # resolve whole file by role
sd resolve <path> -l <id> -u|-i|-r base      # resolve one chunk by role
sd resolve <path> -l <id> -r <ref>      # resolve one chunk by ref
sd resolve <dependent-path>             # accept reviewed edits in another merge-touched file
sd continue                             # finalize the active transaction
```

To cancel the transaction and restore the pre-transaction worktree, index, refs,
and pending state while keeping the source of work alive:

```text
sd abort
```

Do not hand-edit conflict markers and run `git add` or `git commit`; resolve
through `sd resolve` and finalize through `sd continue` so soda's rerere cache
and transaction ledger stay consistent.

## Transaction matrix

| Operation | Conflict worktree | On `sd continue` | On `sd abort` |
| --- | --- | --- | --- |
| `sd pull` / `sd pull <target>` | Current worktree | Commits merge on current stream | Restores pre-pull state |
| `sd sync` | Current worktree | Commits merge **and** publishes bound source branch (do not re-run `sd sync`) | Restores pre-sync state |
| `sd merge <stream>` | Current worktree | Commits two-parent merge (`sd merge continue` is an alias) | Restores pre-merge state (`sd merge abort` is an alias) |
| `sd sidequest refresh <name>` | Sidequest worktree | Updates sidequest base; sidequest stays active for `sd sidequest finish` | Restores pre-refresh sidequest; origin untouched |
| `sd shelf restore` | Current worktree | Writes resolved edits into target pending CL | Restores pre-restore state; shelf stays intact |

## Stable conflict roles

Always prefer role flags over positional side names:

| Role | Flag | Meaning |
| --- | --- | --- |
| `current` | `-u` | Active worktree / stream / sidequest receiving the change |
| `incoming` | `-i` | Source branch, stream, origin, PR target, or shelf being merged in |
| `base` | `-r base` | Common ancestor |

Only `current`, `incoming`, and `base` are resolvable roles. `-r <ref>` resolves
a conflict by explicit ref (whole file or with `-c <id>` for a single chunk).
`sd resolve` takes one concrete repository file path (no globs or `...`).
Bare `sd resolve <path>` can also accept a reviewed non-conflict file touched by
the active merge. Continuation commits accepted merge edits and retains unrelated
staged and working edits uncommitted. Dependent acceptance upgrades merge
transaction metadata to version 3, which older executables reject.

## Related workflows

- Stream merges and ancestry recording: `references/merge.md`
- Refresh-first sidequest finish: [Sidequest finish workflow](sidequest/finish.md)
- PR target pull on a bound sidequest: [Sidequest target-pull workflow](sidequest/target-pull.md)

