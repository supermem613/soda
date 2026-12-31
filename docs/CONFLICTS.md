# Conflicts

Conflicts in soda are first-class state. A conflict is not just marker text in a
file. It is a durable record in the workspace that names the file, the sides, the
merge transaction, and any per-chunk decisions already made.

This matters because soda must be safe for agents. A command may stop at
conflicts, but it must not lose the current work, silently pick a side, or leave
the repo in an untrackable half-state.

## Mental model

A conflict has three durable sides:

| Side | Meaning |
| --- | --- |
| `mine` | Your work: your commits, pending edits, shelf, or sidequest commits |
| `other` | What your work is combined with |
| `base` | The common ancestor of the two sides |

These names do not depend on the direction in which Git combines the sides. A
rebase replays your commit on top of the other work, but your commit is still
`mine`. Conflict markers, `sd conflicts`, `sd resolve -r`, and the viewers all use
these names, and `mine` always comes first.

| Operation | `mine` | `other` |
| --- | --- | --- |
| `sd pull` and `sd sync` | Your commits | Commits from the remote |
| `sd pull` with pending edits | Your pending edits | The pulled commit |
| `sd merge <stream>` | The stream you are on | The stream you name |
| `sd sidequest refresh` (merge or rebase) | The sidequest | The origin |
| `sd shelf restore` | The shelf | The commit in the worktree |

The names do not say where a side is stored. `sd conflicts -l` names the source of
each side in `advice`. Soda uses `local` and `remote` only for a branch on this
device and its copy on a server.

## Unified conflict transaction contract

Every conflict-producing operation must either create one durable conflict
transaction or fail before mutating refs, the index, the worktree, or soda state.
The operation that found the conflict does not get its own command path. Users
always resolve through `sd conflicts`, `sd resolve`, `sd continue`, and
`sd abort`.

The transaction record must carry:

- `origin`: one of `"remote-pull"`, `"stream-merge"`, `"sidequest-refresh"`, and
  `"sidequest-rebase"`.
- `finalizer`: one typed finalizer selected when the transaction is created.
  The finalizer owns the exact `sd continue` behavior for the origin.
- `sideRefs`: stable `base`, `mine`, and `other` refs with names, kinds,
  locations, and commits. Role names stay stable even when the operation type
  changes.
- `targetRefs`: every ref the finalizer may advance, publish, bind, or refresh.
  Default-branch pull and sync must name local branch and remote target refs so
  continue cannot publish or advance refs ambiguously.
- `restoreData`: the abort restore payload for refs, worktree, index, conflict
  records, merge transaction state, opened/changelist ownership, and sidequest
  lease state when relevant.
- `mutationBoundary`: the exact mutable path and ref set. Writes outside that
  boundary are bugs and must fail before finalize.
- `staleStateMetadata`: the observed tips, stream binding, remote tip, state
  token, and worktree token that prove the transaction still matches the state
  it was recorded from.
- `locking`: the workspace lock scope and any sidequest lease or remote-ref
  compare-and-swap required before mutation.
- `journalOrdering`: records and transaction first, worktree writes second,
  flushed-state marker third, finalizer effects last.
- `partialResolutionGuardrails`: validation for unresolved files and chunks,
  edited markers, binary/delete/rename cases, staged changes, untracked
  overwrites, hooks, auth failures, moved remotes, and push failures.

The default rebase of `sd pull` and `sd sync` on the default branch opens no
transaction. A conflict changes nothing, and the error names the commit and its
paths. Use `-M merge` with the same command to resolve the conflict in a merge
transaction.

The command/state matrix is:

| Operation | Origin | `mine` | `other` | Finalizer | Continue result | Abort result | Blocked while active |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `sd pull -M merge` on the default branch | `"remote-pull"` | Local branch tip | Remote branch tip | `"pull"` | Finalizes the recorded pull merge and advances only declared targetRefs | Restores restoreData for refs, index, worktree, conflict records, and state | Second pull, sync, merge, sidequest finish, submit |
| `sd sync -M merge` pull step on the default branch | `"remote-pull"` | Local branch tip | Remote branch tip | `"sync-step"` | Finalizes the merge without publishing it, and reports `published: false` and `next` | Restores restoreData without publishing | Pull, second sync, merge, sidequest finish, submit |
| `sd merge <stream>` | `"stream-merge"` | Current stream | Source stream | `"stream-merge"` | Finalizes the two-parent stream merge | Restores current stream worktree and clears transaction state | Pull, sync, second merge, sidequest finish, submit |
| `sd pull` on a bound stream | `"remote-pull"` | Current stream | Bound remote branch | `"branch-divergence"` | Finalizes the divergence merge and preserves stream binding ownership | Restores the stream worktree without changing the remote binding lease | Pull, sync, merge, sidequest finish, submit |
| `sd sidequest refresh <name>` (rebase) | `"sidequest-rebase"` | Sidequest commit being replayed | Replay tip: the origin plus the commits already replayed | `"sidequest-refresh"` | Resumes replay; another commit can conflict | Restores the original child before the new tip is published | Pull, sync, merge, finish, submit |
| `sd sidequest refresh <name>` (merge) | `"sidequest-refresh"` | Sidequest stream | Origin line | `"sidequest-refresh"` | Updates the sidequest base and leaves the sidequest active | Restores the sidequest worktree and leaves origin untouched | Pull, sync, merge, finish, submit |
| Pending edits that a pull keeps | `"stream-rebase"` | Pending edits | Pulled commit | None | Not needed. The pull is complete, and each resolved file stays a pending edit | Not available | Submit |
| `sd shelf restore` | `"carry"` | Shelf | Commit in the worktree | `"carry"` | Keeps carried conflicts in the same resolve loop until resolved, then resumes the originating finalizer | Restores restoreData and does not drop pending edits silently | Pull, sync, merge, sidequest finish, submit |

### Publication after a conflict

Only a command that asks for a push publishes: `sd push`, `sd sync` without a
conflict, `sd submit -p`, and `sd repair -p`. To finish a merge is never a push,
because nobody has checked the resolved result yet. The command that started the
merge does not change this.

| Finish the merge with | Publishes |
| --- | --- |
| `sd continue` or `sd merge continue` | No |
| `sd submit` | No |
| Continue in the viewer | No |
| `sd submit -p` | Yes |

After a conflicted `sd sync`, the first three report that the result is not
published and name the next command, which is normally `sd push`. The law
`soda/push-only-on-request` keeps push calls out of all other code.

### PR-target branch-divergence transactions

For a PR-backed sidequest, the review stream keeps its bound remote and review
branch while the recorded PR target is brought in explicitly:
The `branch-divergence` finalizer owns this pending pull transaction.

```text
sd pull                                     # argumentless bound-branch pull
sd pull main                                # exact recorded PR target from the bound remote
sd conflicts -l
sd resolve <path> -r mine            # or -r other / -r base
sd continue                                 # only after resolving reported conflicts
sd push                                     # argumentless push to the preserved review binding
```

The explicit target is valid only when `main` is the exact recorded PR target
for the bound remote. A different branch or remote is rejected before fetch.
Resolving and continuing finalizes the recorded branch-divergence transaction
without replacing the review binding. Ordinary bound `sd sync` is allowed inside
an active PR-backed sidequest: it pulls only the bound source branch and then
pushes the bound review branch. It does not select the recorded PR target.
When the target pull is clean, `sd pull` finalizes the local two-parent merge
itself and leaves no pending transaction or opened merge files. For a conflicted
target pull, `sd continue` finalizes the recorded branch-divergence transaction
before that following push. For a conflicted ordinary bound
`sd sync`, resolve every conflict and run `sd continue`; it finalizes the merge
without publishing it. Check the result, then run `sd push`.

Use the executable command `sd push <branch> -t <target>` when explicit
target metadata is needed. Supplying `-t` records explicit target
provenance; when it is omitted, the repository default target is used and
recorded as repo-default provenance. A successful push transitions an active
sidequest to `published`, so it cannot finish locally; use `sd sidequest close
<name>` or `sd sidequest abandon <name>`. An explicit recorded-target pull may
report `target-contained` as an allowed fast-forward outcome, and its following
argumentless `sd push` may make the review empty.

No partial resolution may finalize. `sd continue` must refuse while any
conflict record, unresolved chunk, invalid marker edit, or
untracked overwrite remains inside the transaction. Abort restores the
pre-transaction state, and all writes remain inside the mutation boundary. A
staleStateMetadata check must fail closed before finalization when any observed
tip, token, binding, lease, or remote compare-and-swap has moved. Locking and
journalOrdering are mandatory, and the partialResolutionGuardrails block any
finalize attempt that would commit unresolved content or advance an undeclared
ref.

Mutating commands back up and unstage Git index changes without changing
worktree bytes during cleanup. Resolution reads conflict inputs first, then
unstages its result. Cleanup alone does not resolve conflict markers or Soda
conflict records.

## Standard flow

```text
<operation>
sd conflicts -l
sd resolve <file> [-l <id>] -r mine|other|base
sd continue
```

### Strict completed-pull retry recovery

If `sd continue` created and advanced the local merge commit but then failed while
checking out, an `index.lock` may remain owned by another Git writer. This does
not mean the transaction can be discarded: do not delete `.sd` transaction state
manually and do not use `sd abort` to reverse the completed commit. Never remove
another process's lock. After the owning Git writer releases `index.lock`
naturally, run `sd continue` again. Recovery is only for remote-pull/local-branch
state with no carried conflict records and no unresolved index stages, and only
when `HEAD == target`, the two parents are exactly the ordered recorded commits
of `mine` and `other`, and the existing commit tree equals the recorded partial
tree with the accepted resolution paths from the retained index. Unrelated staged
entries are excluded from this proof and remain pending. Index evidence is required; do not stage, reset, or use
`sd doctor fix` to force acceptance.

This retry takes the normal index lock, completes index metadata and local branch
attachment without replacing unrelated index entries or rewriting worktree paths, preserves later tracked and
untracked edits (including formerly conflicted paths), clears stale state, reports
the original completed commit, makes no second commit, and does not push. A later
`sd continue` after success reports no merge in progress. Evidence that does not
match is rejected and preserves the transaction. `sd abort` remains unchanged and
fails closed if the target moved.

`sd resolve` takes one concrete conflicted repo file or a reviewed file touched
by the active merge. It rejects selector syntax
such as `.`, `...`, `dir/...`, `*`, and `?` because each resolution decision is
recorded against a single file path.

Use `sd abort` instead of `sd continue` when the transaction should be discarded.
Abort restores the active worktree to its pre-transaction content and clears the
transaction.

## Operations that can create conflict transactions

| Operation | `mine` | `other` | Continue result |
| --- | --- | --- | --- |
| `sd merge <stream>` | The current stream | The source stream | Finalizes a 2-parent stream merge |
| `sd pull` on a bound stream | The current stream | The remote branch | Finalizes the recorded merge |
| `sd sidequest refresh <name>` (rebase) | The next sidequest commit | The replay tip | Replays the remaining commits |
| `sd sidequest refresh <name>` (merge) | The sidequest | The origin line | Updates the sidequest base and leaves it active |

The normal sidequest path is refresh-first, so user-facing content conflicts
should be absorbed inside `sd sidequest refresh`, not during finish.

Before a sidequest finish, preview the fold with `sd sidequest finish <name> -n`.
Rebase refresh keeps each commit separate. Finish then combines the changes
into one commit by default for new local sidequests, or keeps each commit with
`-F preserve`. Neither path starts a merge transaction. Inspect the result with
`sd sidequest inspect <name>` and review `sd diff -r <before> -t <after>` from
the receipt. In merge mode, review `sd diff -c <mergeCommit>` instead.

Applying a merge no longer leaves empty directories behind after deletions. The
merge application prunes the directories its own deletions emptied, so the
worktree keeps only the directories the merged tree still contains.

## Reading conflicts

```text
sd conflicts
sd conflicts -l
```

Plain `sd conflicts` reports one record per conflicted file. Use it for a quick
inventory.

`sd conflicts -l` reports one record per conflict region. Each chunk has a
content-addressed `chunk` id. Use this when resolving part of a file without
taking a whole side.

The record includes `mineRef` and `otherRef`, which name the source of each side.
Prefer `mine`, `other`, and `base` in automation because they mean the same in every
operation:

```text
sd resolve src/file.ts -r mine
sd resolve src/file.ts -r other
sd resolve src/file.ts -r base
```

## Resolving a whole file

Name the side when one side is correct:

```text
sd resolve src/file.ts -r mine
sd resolve src/file.ts -r other
sd resolve src/file.ts -r base
```

Use bare `sd resolve <file>` only after editing the file yourself and removing
all conflict markers:

```text
# edit src/file.ts
sd resolve src/file.ts
```

Bare resolve refuses while marker text remains, so marker text is not silently
committed as a resolution.

If the resolution needs edits in a non-conflict file touched by the active merge,
edit that file and run `sd resolve <file>` to accept it too. Continuation includes
the original conflict files and these explicitly accepted dependent files.
Other staged and working edits stay uncommitted. Continuation does not check out
the merge over those working edits.

Dependent acceptance uses version 3 merge transaction metadata. Older executables
reject this version instead of silently omitting the accepted files. Use the same
or a newer executable to continue or abort. An interrupted clean transaction with
ambiguous index edits requires explicit review through `sd resolve <file>` before
continuation can proceed.

Dependent acceptance supports regular files and deletions. Unsupported Git
modes, links and directories are rejected without accepting or deleting them.

## Resolving one chunk

```text
sd conflicts -l
sd resolve src/file.ts -l <chunk-id> -r mine
sd resolve src/file.ts -l <chunk-id> -r other
sd resolve src/file.ts -l <chunk-id> -r base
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

Finish refuses a stale sidequest, so finish itself never stops at a conflict.

## Abort

```text
sd abort
```

Abort restores every path touched by the transaction to the pre-transaction
state, clears conflict records, and removes the merge transaction.

For sidequest refresh, run abort from the sidequest worktree. The origin remains
untouched and the sidequest stays active.

### Abort with unreadable records

`sd abort` also works if no command can read the conflict records, because an older
`sd` wrote them or because they are damaged. `sd doctor` reports such a record and
names the next command. `sd doctor fix` closes the operation in the same way as
`sd abort`. A conflict with readable records is not damage, so `sd doctor fix` leaves it
open.

Abort first saves a backup in `.sd/aborted-conflicts/<id>`: the records, and each
file that it is about to change. Then it does one of two things:

| The merge record | Files | Result |
| --- | --- | --- |
| Names the files, and `HEAD` has not moved | Restores the files that the merge wrote to `HEAD` | `restored` lists them |
| Is missing or damaged, or `HEAD` has moved | Changes no file | `check` lists the changed files to look at |

Your edits in other files stay in both cases. Soda does not delete the backups.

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
sd conflicts -l
```

Resolve every reported path or chunk, then retry `sd continue`.

### `sd resolve` says that a value is not a side

`-r` accepts `mine`, `other`, `base`, and the exact `mineRef` or `otherRef` that
`sd conflicts -l` shows.

### A file still shows markers after resolving one chunk

That is expected when the file has multiple conflict chunks. Resolve the
remaining chunks or edit the whole file and run bare `sd resolve <file>`.

### You are unsure which side to take

Start with:

```text
sd conflicts -l
```

Compare `mine`, `other`, and `base`. If neither side is correct, edit the file manually and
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

## Shelf restore

`sd shelf restore` compares three versions of each path: the shelf (`mine`),
`HEAD` (`other`), and the commit below the shelf (`base`). If
only one side changed the path, restore takes that side. If both changed it and
the text cannot be merged, restore records a conflict:

| Case | File in the worktree |
| --- | --- |
| Both sides edited the same lines | Text with conflict markers and the base text |
| Both sides added the path with different text | Text with conflict markers |
| One side deleted the path and the other changed it | The changed version, without markers |
| Both sides changed a binary file | The shelved bytes, without markers |

Use `sd resolve <path> -r mine`, `-r other`, or `-r base`, or edit the file and run
`sd resolve <path>`. A shelf that an older `sd` saved does not record its base
commit. For such a shelf, restore uses the original bytes in the archive.
