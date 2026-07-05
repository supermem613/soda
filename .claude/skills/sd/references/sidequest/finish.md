# Sidequest finish workflow

Finish is refresh-first. The origin should only be touched after the sidequest has absorbed current origin changes.

Do not finish a sidequest while the repo has known failing tests. Fix or
explicitly isolate the failures first, then rerun the smallest relevant test
command before finishing. To enforce this automatically, configure the finish
check gate (see below) so a red tree cannot be folded at all.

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

- The check runs in the refreshed sidequest worktree before the merge exists. A
  failure blocks finish, leaves the origin untouched, and keeps the sidequest
  active so it can be fixed and finished again.
- `sd sidequest finish <name> --dry-run` reports the resolved gate as
  `finishCheck: { configured, mode, command, cwd }` without running it.
- `sd sidequest finish <name> --force` skips the gate and audits the bypass by
  recording `Sidequest-Finish-Check: bypassed via --force` on the merge commit
  and `finishCheck.bypassed: true` in the result. Use it only when a fold must
  land despite a red or unrunnable check.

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
