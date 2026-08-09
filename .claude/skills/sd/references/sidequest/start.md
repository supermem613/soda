# Sidequest start workflow

Use a sidequest when the work needs an isolated local worktree but should still fold back into the current repo through `sd`.

## Local versus bound sidequests

A local sidequest is an isolated worktree for changes that will be refreshed from
its origin and finished back into that origin. A bound or published sidequest is
also associated with a review or PR target; keep that sidequest and its binding
intact while reconciling the target.

For PR target work on a bound or published sidequest, use the
[Sidequest target-pull workflow](target-pull.md). Do not use the local
refresh/finish path as a substitute for target reconciliation.

## Start

```text
sd status
sd sidequest start <name>
sd sidequest start <name> --owner <id>
sd sidequest start <name> --metadata run.host=claude --metadata run.sessionRef=<id>
sd sidequest path <name>
```

Start from the worktree and stream that should receive the work later. The sidequest records that origin, and finish must run from that same origin worktree or from inside the sidequest itself.

### Opaque metadata for AI session recovery

soda stores opaque string pairs only. Skills own key meaning. Canonical keys:

| Key | Meaning |
| --- | --- |
| `run.host` | Host product: `copilot`, `claude`, or `codex` |
| `run.sessionRef` | Host session id used by that product's resume flag |
| `run.attemptId` | Pre-launch attempt id (bind before the host process starts) |
| `run.updatedAt` | ISO timestamp of the last metadata write by the skill |

Update after launch or on rebind:

```text
sd sidequest metadata <name> --set run.sessionRef=<id> --if-match run.sessionRef=<old>
sd sidequest list
```

Resume same session when possible (host-specific):

- Copilot: `copilot --resume=<run.sessionRef>`
- Claude: `claude --resume <run.sessionRef>`
- Codex: `codex resume <run.sessionRef>`

If resume fails (missing/expired session), cold-start a new host session, then CAS-update `run.sessionRef`. Agency crash watchers and GC policy stay outside soda.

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

For a local sidequest, do not run `sd pull`, `sd push`, or ordinary `sd sync`
inside the active sidequest. If the origin advances, refresh from the origin or
from inside the sidequest with:

```text
sd sidequest refresh <name>
```

or, from inside the sidequest:

```text
sd sidequest refresh
```

This local refresh rule does not authorize an unrestricted pull. If the sidequest
is bound or published and its PR target must be reconciled, stop and follow
[Sidequest target-pull workflow](target-pull.md), preserving the existing review
binding. For ordinary bound-source reconciliation, `sd sync` is allowed: it pulls and
pushes only the bound source branch, not the PR integration target. If it
conflicts, resolve it with `sd resolve`; `sd continue` finalizes and publishes
the bound source branch, so do not run `sd sync` again.

After publication, a published sidequest is not a local finish candidate. Use
`sd sidequest close <name>` or `sd sidequest abandon <name>` for its remote
lifecycle.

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
