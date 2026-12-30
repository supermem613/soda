# Merging streams and recording ancestry (`sd merge`)

Use `sd merge` to fold a local stream into the current stream or to record a
fetched remote branch as merge ancestry without altering working-tree bytes.

Do not use raw `git merge` inside a soda-managed workspace; it bypasses soda's
conflict records, resolution cache, and transaction restoration state.

## Merge a local stream

```text
sd merge <stream>        # merge local <stream> into the current stream
sd merge -f <stream>     # force the merge even when opened files exist
```

- Clean merges commit a two-parent merge directly onto the current stream.
- Conflicted merges create a durable `stream-merge` conflict transaction (see
  [Conflict workflow](conflict-workflow.md)).

## Resolving a conflicted merge

When `sd merge <stream>` reports conflicts, resolve every recorded conflict
before finalizing:

```text
sd conflicts -l                       # inspect conflict files and per-chunk IDs
sd resolve <path> -u|-i|-r base            # resolve whole file (current / incoming / base)
sd resolve <path> -l <id> -r <ref>    # resolve one conflict chunk by ref
sd merge continue                     # finalize the two-parent stream merge (or `sd continue`)
```

To cancel the in-flight merge and restore the pre-merge worktree, index, refs,
and pending state:

```text
sd merge abort                        # or `sd abort`
```

Role mapping during `sd merge <stream>`:

| Role | Flag | Side |
| --- | --- | --- |
| `current` | `-u` | Active stream receiving the merge |
| `incoming` | `-i` | Source `<stream>` being merged in |
| `base` | `-r base` | Common ancestor |

## Record remote ancestry without changing tree bytes (`sd merge ancestry`)

Use `sd merge ancestry` when the current tree already holds the exact desired
state and you need a two-parent merge commit recording a fetched remote branch
as the second parent (similar in intent to `git merge -s ours`):

```text
sd merge ancestry -n <remote>/<branch>                  # preview without changing history
sd merge ancestry -d "<reason>" <remote>/<branch>       # record ancestry; keep current tree exact
```

Requirements and safeguards:

- `<source>` must be a qualified remote branch such as `origin/main` (first `/`
  splits remote from branch).
- `-d <text>` is required unless `-n` is passed to preview.
- Requires a clean worktree, zero opened files, no active merge transaction, and
  no incomplete unsubmit transaction.
- Fetches `<remote>/<branch>` before recording it as the second parent while
  preserving the current tree verbatim.

## When to use sidequest finish instead

If the work lives in a registered sidequest worktree, do not manually run
`sd merge` on its stream. Use the refresh-first sidequest fold flow in
[Sidequest finish workflow](sidequest/finish.md) so the registry, finish check
gate, and worktree cleanup stay consistent.
