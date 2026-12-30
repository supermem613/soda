# Sidequest finish workflow

This is the local refresh/finish workflow: it absorbs changes from the sidequest's
origin and folds the local sidequest back into that origin.

For a published or bound sidequest whose PR target must be reconciled, use the
[Sidequest target-pull workflow](target-pull.md) instead. Do not use local
refresh/finish as a PR-target pull; preserve the existing sidequest and review
binding.

An active sidequest becomes published after its bound result is pushed. A
published sidequest cannot use local `sd sidequest finish <name>`; local finish
is refused for that lifecycle. Close it with `sd sidequest close <name>` or
abandon it with `sd sidequest abandon <name>` instead.
The prose labels `sd sidequest close <name>published` and
`sd sidequest abandon <name>published` describe the published lifecycle; they
are not additional command arguments. Run the executable forms above.

Finish is refresh-first. The origin should only be touched after the sidequest has absorbed current origin changes.

Do not finish a sidequest while the repo has known failing tests. Fix or
explicitly isolate the failures first, then rerun the smallest relevant test
command before finishing. To enforce this automatically, configure the finish
check gate (see below) so a red tree cannot be folded at all.

## Choose the finish mode

Check `sd sidequest status <name>`. A new local sidequest normally saves
`integrationMode: rebase` and `finishMode: squash` at start. Refresh replays
each unpublished commit onto the immediate local origin. **Only finish
combines commits.** The saved mode does not change if config changes later.

```text
sd sidequest finish <name> -n
sd sidequest finish <name> -F preserve -n
sd sidequest finish <name> -F preserve
```

Use the first command to check the saved choice. The last two show how to
preview and then keep individual commits for one finish. A preview does not
save an override. Check `finishMode`, `commitCount` (source commits),
`landingCommitCount` (commits added to the origin), and `subject`.

- `-F squash`: make one commit from the child's final tree with only the
  origin tip as parent. The default message is `Finish sidequest <name>`.
  Supply `-d "<text>"` to change it. An empty range adds no commit. If changes
  cancel out, squash stops and leaves the child available for preserve.
- `-F preserve`: advance to the child tip without changing commit IDs or
  messages after refresh. Do not supply `-d`.
- A rebase entry without `finishMode` uses preserve. An entry without
  `integrationMode` uses merge. Merge retains two parents, supports `-d` and
  `-t` recovery, and rejects `-F`. Published sidequests cannot finish locally.

## Where finish runs

Finish runs from the sidequest's **origin worktree** or from **inside the
sidequest** itself. Any other worktree is refused.

- Rebase finish requires a clean, unpaused child and a clean origin. Run
  refresh first if the origin has moved. Finish updates the origin checkout.
- From the origin, finish normally removes the child (`pruned`). From inside,
  it leaves an `orphaned` directory. Retry rebase finish from the origin to
  complete cleanup using the recorded result.

For a heavy worktree (a large `node_modules`, tens of thousands of files), an
origin finish spends a few extra seconds removing the directory (~7s for 30k
files on Windows over a ~4s baseline). Finish from inside to return immediately
and let the reclaim happen later.

## Batch finish

Finish a whole batch in one call, for unattended multi-agent operation:

```text
sd sidequest finish -a
sd sidequest finish -O <id>
```

- `-a` finishes every sidequest in this repo; `-O <id>` restricts to that owner.
  A `<name>` always targets one sidequest and overrides batch flags.
- Batches use the saved modes in name order. Do not pass `-F` or `-d`.
  A stale rebase entry reports `needs-refresh`. Refresh it separately. Only
  merge entries auto-refresh. Resolve any conflicts in the child.

## Finish check gate

`sidequest.finishCheck` gates finish on a check that must pass before the fold
touches the origin. It is tri-state:

| Value | Behavior |
| --- | --- |
| unset / `off` | No gate (default). |
| `auto` | Run the detected package-manager test script; skip loudly if there is no real test script. |
| any other value | Run it as an explicit command, split on whitespace (for example `npm run ci`). |

```text
sd config set sidequest.finishCheck auto
sd config set sidequest.finishCheck "npm run ci"
sd config unset sidequest.finishCheck
```

- Finish runs the configured check in the refreshed sidequest worktree.
  If it fails, the origin stays unchanged and the sidequest stays active.
  Fix the failure and retry finish.
- `sd sidequest finish <name> -n` reports the resolved gate as
  `finishCheck: { configured, mode, command, cwd }` without running it.
- Lowercase `-f` skips only the configured check. It records
  `finishCheck.bypassed: true` in the result and adds a note in merge mode.
  It does not select a finish mode or bypass cleanliness or freshness checks.
- A submitted commit inside the sidequest is not a finished sidequest. A clean
  `sd status` only proves the sidequest worktree has no opened files. Finish is
  complete only after the finish command returns a successful terminal result
  and `sd sidequest list` confirms the sidequest is no longer `active`.

## Standard path

```text
sd sidequest finish <name> -n
sd sidequest refresh <name>
sd conflicts -l
sd resolve <path> [-l <id>] -u|-i|-r base
sd continue
sd sidequest finish <name>
```

If `-n` reports the sidequest is not stale, `sd sidequest finish <name>` can land directly.

## Preview, review, and inspect after finish

Preview the fold before you land it:

```text
sd sidequest finish <name> -n
```

Before finish, `sd diff -s <name>` shows the net committed and working changes.
After a rebase finish, use `receipt.before` and `receipt.after` to review the
actual origin range. `receipt.childTip` identifies the source, not necessarily
the commit on the origin. After interruption, retry `sd sidequest finish <name>`
from the origin without overrides. Soda reuses the prepared commit.

```text
sd diff -r <before> -t <after>
sd sidequest inspect <name>
sd sidequest history
```

For merge mode, use `sd diff -c <mergeCommit>` from the receipt instead.

After any finish attempt, verify the lifecycle state before reporting success:

```text
sd sidequest list
```

An `active` state alone cannot prove whether an interrupted finish landed.
Inspect the receipt and retry from the origin. For `orphaned` entries, check
`after` for rebase or `mergedCommit` for merge before reporting success.

## Cleanup receipt

Every finish reports `cleanup` in its result:

| Value | Meaning |
| --- | --- |
| `pruned` | The fold committed and the worktree directory was removed. |
| `orphaned` | The fold committed but the directory could not be removed yet (finish from inside, or a process pinned it). Reclaimed by `sd doctor fix` or the next `sd sidequest start`. |
| `finishing` | The stream advanced during finish, so the sidequest was not pruned. Re-run `sd sidequest finish <name>`. |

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
sd conflicts -l
sd resolve <path> -u
sd resolve <path> -l <id> -i
sd continue
```

For **rebase**, current is the replay tip, incoming is the child commit being
replayed, and base is its parent. `sd continue` can stop at another conflict.
If local edits block the next step, save them outside the worktree and restore
the listed paths. Move any ignored file that blocks a conflict marker outside
the worktree. Retry `sd continue`, or use `sd abort` to cancel instead.

For **merge**, use these roles:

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
