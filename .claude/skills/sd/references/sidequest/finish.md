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

## Where finish runs

Finish runs from the sidequest's **origin worktree** or from **inside the
sidequest** itself. Any other worktree is refused.

- From the origin the merge writes into the checked-out tree, then prunes the
  sidequest directory (reported `pruned`).
- From inside the sidequest the fold is cwd-independent: it advances the origin
  ref at the object level and the origin worktree refreshes lazily on its next
  command. It cannot delete the directory it is standing in, so it reports
  `orphaned`; `sd doctor --fix` or the next `sd sidequest start` reclaims it.

For a heavy worktree (a large `node_modules`, tens of thousands of files), an
origin finish spends a few extra seconds removing the directory (~7s for 30k
files on Windows over a ~4s baseline). Finish from inside to return immediately
and let the reclaim happen later.

## Batch finish

Finish a whole batch in one call, for unattended multi-agent operation:

```text
sd sidequest finish --all
sd sidequest finish --owner <id>
```

- `--all` finishes every sidequest in this repo; `--owner <id>` restricts to that
  owner. A name always names a single target and wins over the batch flags.
- The batch is deterministic (entries ordered by name) and self-heals co-based
  staleness: folding one sidequest advances the origin, so a later sidequest
  started from the same base is auto-refreshed onto the advanced origin before it
  folds. A clean auto-refresh proceeds; a conflicting auto-refresh yields a
  per-item `needs-refresh` receipt and the batch moves on, leaving that sidequest
  to resolve inside its worktree. A batch never crosses repos.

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
- A submitted commit inside the sidequest is not a finished sidequest. A clean
  `sd status` only proves the sidequest worktree has no opened files. Finish is
  complete only after the finish command returns a successful terminal result
  and `sd sidequest list` confirms the sidequest is no longer `active`.

### Performance gate (opt-in)

```text
sd config set sidequest.finishCheck "npm run perf-gate"
```

This gate compares the sidequest candidate to its origin tip on the
same machine in one execution window. It provisions and cleans a temporary
baseline worktree, builds each side once, interleaves measurements, uses one
warmup and three timed runs per side at concurrency 8, compares the
minimum elapsed time, and blocks when the candidate is slower than 1.05x
baseline. Finish gives this check a 30-minute timeout instead of the normal
10-minute check timeout. No timing baseline is stored. CLI-only overrides are
`--base <ref>`, `--tolerance <ratio>`, `--warmups <count>`, `--runs <count>`,
and `--concurrency <count>`. Normal sidequest finish flows auto-resolve the
origin tip for the baseline.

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

After any finish attempt, verify the lifecycle state before reporting success:

```text
sd sidequest list
```

If the target sidequest is still `active`, finish did not land. Report the
blocking error and the configured `finishCheck` command instead of saying the
sidequest finished. If the target remains only as `orphaned`, require
`mergedCommit` to match the finish receipt before calling it folded.

## Cleanup receipt

Every finish reports `cleanup` in its result:

| Value | Meaning |
| --- | --- |
| `pruned` | The fold committed and the worktree directory was removed. |
| `orphaned` | The fold committed but the directory could not be removed yet (finish from inside, or a process pinned it). Reclaimed by `sd doctor --fix` or the next `sd sidequest start`. |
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
