# Conflict and sidequest workflow

Use the same conflict path for sidequests, stream merges, pull, and sync:

```text
operation
sd conflicts --chunks
sd resolve <path> [--chunk <id>] --current|--incoming|--base
sd continue
```

Use `sd abort` to restore the pre-transaction worktree and keep the source of the work alive.

## Sidequest finish

Sidequest finish is refresh-first. Do not use raw git replay or cherry-pick.
Do not finish a sidequest while the repo has known failing tests. Fix or
explicitly isolate the failures first, then rerun the smallest relevant test
command before finishing.

```text
sd sidequest finish <name> --dry-run
sd sidequest refresh <name>
sd conflicts --chunks
sd resolve <path> [--chunk <id>] --current|--incoming|--base
sd continue
sd sidequest finish <name>
```

`sd sidequest finish <name>` refuses to touch the origin when the sidequest is stale. Run `sd sidequest refresh <name>` first so conflicts are recorded and resolved inside the sidequest worktree.

## Preview before finish, inspect after finish

Before you run the real finish command, preview the fold-back with:

```text
sd sidequest finish <name> --dry-run
```

That preview exposes the stream preview commands for the sidequest. After a successful finish, inspect the resulting merge commit with `sd sidequest inspect <mergeCommit>` or review it with `sd diff -c <mergeCommit>` / `sd vdiff -c <mergeCommit>`. Use `sd sidequest history` to list recently finished sidequests from the finish receipts' commit trailers. The merge commit in the finish receipt is the single source of truth after finish.

## Roles

Conflict sides use stable role names:

| Role | Meaning |
| --- | --- |
| `current` | The side the active worktree is on |
| `incoming` | The side being merged in |
| `base` | The common ancestor |

Prefer role flags over positional names:

```text
sd resolve src/file.ts --current
sd resolve src/file.ts --chunk <id> --incoming
```

Only `current`, `incoming`, and `base` are resolvable roles.

## Abort and continue

`sd continue` finalizes the active transaction after all recorded conflicts are resolved. For a sidequest refresh, it updates the sidequest base and leaves the sidequest active. Then `sd sidequest finish <name>` lands and prunes it.

`sd abort` restores the active worktree to the pre-transaction state. For a sidequest refresh, it restores the sidequest and leaves the origin untouched.
