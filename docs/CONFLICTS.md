# Conflicts

Conflicts in soda are first-class state. A conflict is not just marker text in a
file. It is a durable record in the workspace that names the file, the sides, the
merge transaction, and any per-chunk decisions already made.

This matters because soda must be safe for agents. A command may stop at
conflicts, but it must not lose the current work, silently pick a side, or leave
the repo in an untrackable half-state.

## Mental model

A conflict has three durable sides:

| Role | Meaning |
| --- | --- |
| `base` | The common ancestor of the two sides |
| `current` | The side the active worktree was on when the transaction started |
| `incoming` | The side being brought in |

`sd conflicts --chunks` reports those same sides per conflict chunk. Only
`base`, `current`, and `incoming` are accepted by `sd resolve` role flags.

## Standard flow

```text
<operation>
sd conflicts --chunks
sd resolve <path> [--chunk <id>] --current|--incoming|--base
sd continue
```

Use `sd abort` instead of `sd continue` when the transaction should be discarded.
Abort restores the active worktree to its pre-transaction content and clears the
transaction.

## Operations that can create conflict transactions

| Operation | What is current | What is incoming | Continue result |
| --- | --- | --- | --- |
| `sd merge <stream>` | The current stream | The source stream | Finalizes a 2-parent stream merge |
| `sd pull` on a bound stream | The current stream | The remote branch | Finalizes the recorded merge |
| `sd sync` on a bound stream | The current stream | The remote branch | Finalizes the recorded merge |
| `sd sidequest refresh <name>` | The sidequest | The origin line | Updates the sidequest base and leaves it active |
| `sd sidequest finish <name>` | The origin line | The sidequest | Finalizes finish and prunes the sidequest |

The normal sidequest path is refresh-first, so user-facing content conflicts
should be absorbed inside `sd sidequest refresh`, not during finish.

Before a sidequest finish, preview the fold with `sd sidequest finish <name> --dry-run`.
That preview exposes the stream preview commands so you can confirm what would be
folded back before you land it. After a successful finish, inspect the resulting
merge commit with `sd sidequest inspect <mergeCommit>` or review it with
`sd diff -c <mergeCommit>` / `sd vdiff -c <mergeCommit>`. The finish receipt is
how you recover the merge commit, and after finish that merge commit is the single
source of truth.

## Reading conflicts

```text
sd conflicts
sd conflicts --chunks
```

Plain `sd conflicts` reports one record per conflicted file. Use it for a quick
inventory.

`sd conflicts --chunks` reports one record per conflict region. Each chunk has a
content-addressed `chunk` id. Use this when resolving part of a file without
taking a whole side.

The record includes the side refs. Those refs are identities, not positions.
Prefer role flags in automation because they stay stable across operation types:

```text
sd resolve src/file.ts --current
sd resolve src/file.ts --incoming
sd resolve src/file.ts --base
```

## Resolving a whole file

Use a role flag when one side is correct:

```text
sd resolve src/file.ts --current
sd resolve src/file.ts --incoming
sd resolve src/file.ts --base
```

Use bare `sd resolve <file>` only after editing the file yourself and removing
all conflict markers:

```text
# edit src/file.ts
sd resolve src/file.ts
```

Bare resolve refuses while marker text remains, so marker text is not silently
committed as a resolution.

## Resolving one chunk

```text
sd conflicts --chunks
sd resolve src/file.ts --chunk <chunk-id> --current
sd resolve src/file.ts --chunk <chunk-id> --incoming
sd resolve src/file.ts --chunk <chunk-id> --base
```

The file remains conflicted until every conflict chunk is decided. Once the last
chunk is decided, soda writes the resolved file, records the resolution cache, and
clears the conflict record.

## Continue

```text
sd continue
```

Continue finalizes the active transaction. It refuses when any conflict record
remains.

For normal stream and remote-branch merges, continue creates the recorded
2-parent merge commit.

For sidequest refresh, continue updates the sidequest base and leaves the
sidequest active. Return to the origin worktree and run:

```text
sd sidequest finish <name>
```

For sidequest finish, continue finalizes the merge and then runs the sidequest
prune path, including the source lease.

## Abort

```text
sd abort
```

Abort restores every path touched by the transaction to the pre-transaction
current side, clears conflict records, and removes the merge transaction.

For sidequest refresh, run abort from the sidequest worktree. The origin remains
untouched and the sidequest stays active.

For sidequest finish, abort restores the origin and reactivates only the
sidequest tied to that finish transaction.

## Rerere cache

When a conflict is resolved, soda records the resolution in a content-addressed
cache keyed by the conflict triple. If the same conflict appears again, soda can
apply the cached resolution automatically.

Chunk-level resolutions are cached too. That lets a later merge reuse a known
chunk decision even when the whole file changed in unrelated regions.

## Troubleshooting

### `sd continue` says conflicts remain

Run:

```text
sd conflicts --chunks
```

Resolve every reported path or chunk, then retry `sd continue`.

### `sd resolve` says a role is not a side

Use `sd conflicts --chunks` and inspect the role data. `--current`,
`--incoming`, and `--base` are the role flags. `candidate` and `union` are
inspection fields, not accepted resolve flags.

### A file still shows markers after resolving one chunk

That is expected when the file has multiple conflict chunks. Resolve the
remaining chunks or edit the whole file and run bare `sd resolve <file>`.

### You are unsure which side to take

Start with:

```text
sd conflicts --chunks
```

Compare `base`, `current`, and `incoming`. Use `candidate` and `union` as
additional context only. If neither side is correct, edit the file manually and
run bare `sd resolve <file>`.

### You started the wrong transaction

Run:

```text
sd abort
```

Then rerun the intended operation.

### Do not use raw git for active soda conflicts

Do not use raw `git merge --abort`, `git cherry-pick`, manual ref edits, or
manual deletion of `.sd` state while a soda conflict transaction is active. Those
paths bypass the conflict records, transaction metadata, resolution cache, and
sidequest lifecycle cleanup.
