# Sidequest start workflow

Use a sidequest when the work needs an isolated local worktree but should still fold back into the current repo through `sd`.

## Start

```text
sd status
sd sidequest start <name>
sd sidequest path <name>
```

Start from the worktree and stream that should receive the work later. The sidequest records that origin, and finish must run from that same origin worktree or from inside the sidequest itself.

Use a custom root when you need a predictable location:

```text
sd sidequest start <name> --root <dir>
```

## Work inside the sidequest

```text
cd <sidequest-path>
sd status
# edit files
sd submit -d "<description>"
```

Do not run `sd pull`, `sd push`, or `sd sync` inside an active sidequest. Sidequests are local-only. If the origin advances, refresh from the origin or from inside the sidequest with:

```text
sd sidequest refresh <name>
```

or, from inside the sidequest:

```text
sd sidequest refresh
```

## Preview, review, and inspect

Before finish, preview the fold-back with:

```text
sd sidequest finish <name> --dry-run
```

This exposes the stream preview commands that show what would be folded back.
After a successful finish, inspect the resulting merge commit with:

```text
sd sidequest inspect <mergeCommit>
sd sidequest inspect <name>
sd diff -c <mergeCommit>
sd vdiff -c <mergeCommit>
```

Use `sd sidequest history` to list recently finished sidequests from the finish receipts' commit trailers. The merge commit from the finish receipt is the single source of truth after finish.

## Inspect and recover

```text
sd sidequest list
sd sidequest diagnose <name>
sd sidequest recover <name> --to <known-good-tip>
```

Use diagnose before recovery. Recovery resets the sidequest stream and worktree to an explicit known-good tip.

## Abandon

```text
sd sidequest abandon <name>
sd sidequest abandon <name> -f
```

Plain abandon refuses when the sidequest has uncommitted work. `-f` discards the sidequest and its work.
