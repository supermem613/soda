# Sidequest finish workflow

Finish is refresh-first. The origin should only be touched after the sidequest has absorbed current origin changes.

Do not finish a sidequest while the repo has known failing tests. Fix or
explicitly isolate the failures first, then rerun the smallest relevant test
command before finishing.

## Standard path

```text
sd sidequest finish <name> --dry-run
sd sidequest refresh <name>
sd conflicts --chunks
sd resolve <path> [--chunk <id>] --current|--incoming|--base
sd continue
sd sidequest finish <name>
```

If `--dry-run` reports the sidequest is not stale, `sd sidequest finish <name>` can land directly.

## Preview, review, and inspect after finish

Preview the fold before you land it:

```text
sd sidequest finish <name> --dry-run
```

That preview exposes the stream preview commands so you can inspect the planned merge before finish. A successful finish emits a receipt that names the merge commit. After finish, review the fold with:

```text
sd diff -c <mergeCommit>
sd vdiff -c <mergeCommit>
sd sidequest inspect <mergeCommit>
sd sidequest inspect <name>
sd sidequest history
```

`sd sidequest history` lists recently finished sidequests using the finish receipts' commit trailers. The merge commit from the finish receipt is the single source of truth after finish.

## Stale sidequest rule

`sd sidequest finish <name>` refuses before mutating the origin when the origin has advanced since the sidequest fork point. That is intentional. Run refresh first so conflicts are recorded inside the sidequest worktree.

```text
sd sidequest refresh <name>
```

Refresh outcomes:

| Status | Meaning | Next |
| --- | --- | --- |
| `up-to-date` | Origin did not advance | Run finish |
| `refreshed` | Origin changes were absorbed cleanly | Run finish |
| `conflicted` | Conflicts were recorded in the sidequest | Resolve there, then continue |

## Resolve refresh conflicts

Run conflict commands from the sidequest worktree when refresh conflicts.

```text
sd conflicts --chunks
sd resolve <path> --current
sd resolve <path> --chunk <id> --incoming
sd continue
```

Use stable roles:

| Role | Meaning |
| --- | --- |
| `current` | The sidequest side |
| `incoming` | The origin side being refreshed in |
| `base` | The common ancestor |

After `sd continue`, the sidequest remains active with an updated base. Return to the origin worktree and run:

```text
sd sidequest finish <name>
```

## Abort

```text
sd abort
```

When refresh is in conflict, run abort from the sidequest worktree. It restores the sidequest to the pre-refresh state and leaves the origin untouched.

## Do not use raw git replay

Do not use `git cherry-pick`, `git merge`, or manual ref edits to land sidequest work. Those paths bypass soda's sidequest registry, conflict records, rerere cache, and prune logic.
