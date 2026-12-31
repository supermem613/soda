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
sd sidequest start <name> -O <owner-id>
sd sidequest start <name> -l <root-dir>
sd sidequest start <name> -e <target-stream>                 # PR-backed sidequest bound to target stream
sd sidequest start <name> -M rebase|merge                    # override sidequest.integrationMode for this start
sd sidequest start <name> -s auto|install|off                # override sidequest.setup for this start
sd sidequest start <name> -w <path1> -w <path2>              # sparse checkout paths, one per -w (override sidequest.sparse)
sd sidequest start <name> -p run.host=claude -p run.sessionRef=<id>
sd sidequest path <name>
```

Start from the worktree and stream that should receive the work later. The
sidequest records that origin, and local finish must run from that same origin
worktree or from inside the sidequest itself.

New local starts save `sidequest.integrationMode` (default `rebase`).
`-M <rebase|merge>` overrides it for one start and is not valid with `-e`. Rebase
starts also save `sidequest.finishMode` (default `squash`). To keep each
rebased commit by default, run `sd config set sidequest.finishMode preserve`
before start. Later config changes do not change existing sidequests.
`-e` starts keep their PR workflow.

Worktree root and setup defaults:

- Base directory defaults to `sidequest.root` (`~/.sd/sidequests`). On Windows,
  if the resolved path exceeds `MAX_PATH`, soda falls back to `<drive>:\s`.
- Dependency setup defaults to `sidequest.setup` (`auto`). On ReFS volumes on
  Windows, soda can Copy-on-Write clone dependency trees from a healthy donor
  worktree instead of re-installing.
- `-z` captures a performance report here, as on every other command. It takes no value.

### Opaque metadata for AI session recovery (`sd sidequest metadata`)

Soda stores opaque string pairs only. Skills own key meaning. Canonical keys:

| Key | Meaning |
| --- | --- |
| `run.host` | Host product: `copilot`, `claude`, or `codex` |
| `run.sessionRef` | Host session id used by that product's resume flag |
| `run.attemptId` | Pre-launch attempt id (bind before the host process starts) |
| `run.updatedAt` | ISO timestamp of the last metadata write by the skill |

Read, CAS-update, unset, or clear metadata (single-letter flags only):

```text
sd sidequest metadata <name>                                              # read all metadata
sd sidequest metadata <name> -p run.sessionRef=<id> -i run.sessionRef=<old>
sd sidequest metadata <name> -u run.attemptId                             # unset one key
sd sidequest metadata <name> -x                                           # clear all metadata
sd sidequest list
```

`-i <k=v>` writes only if the key already has that value. If the value is different
or the key is not set, the command fails and changes nothing.

Resume same session when possible (host-specific):

- Copilot: `copilot --resume=<run.sessionRef>`
- Claude: `claude --resume <run.sessionRef>`
- Codex: `codex resume <run.sessionRef>`

If resume fails (missing/expired session), cold-start a new host session, then
CAS-update `run.sessionRef` with `-i`. Agency crash watchers and GC policy stay
outside soda.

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
conflicts, resolve it with `sd resolve`; `sd continue` finalizes the
merge without publishing it. Check the result, then run `sd push`.

After publication, a published sidequest is not a local finish candidate. Use
`sd sidequest close <name>` or `sd sidequest abandon <name>` for its remote
lifecycle.

## Preview, review, and inspect

Before finish, preview the fold-back with:

```text
sd sidequest finish <name> -n
```

Review the net committed and working changes from the origin with
`sd diff -s <name>`. After finish, inspect the receipt by name:

```text
sd sidequest inspect <name>
sd sidequest history
```

For squash or preserve, use `sd diff -r <before> -t <after>` from the receipt.
For merge, use `sd diff -c <mergeCommit>`. See [Finish](finish.md).

## Inspect, backup, recover, close, reclaim, and abandon

```text
sd sidequest list
sd sidequest status <name>
sd sidequest review <name>
sd sidequest diagnose <name>
sd sidequest recover <name> -t <known-good-tip>
sd pack -s <name> -o <external-backup.dpk>       # net backup without mutating source
sd sidequest reclaim [name]                      # reclaim orphaned sidequest directory
sd sidequest close <name>                        # close a published sidequest
sd sidequest abandon <name>                      # discard a clean sidequest
sd sidequest abandon <name> -f                   # discard sidequest and uncommitted work
```

Use `sd sidequest diagnose <name>` before `sd sidequest recover`. Recovery
resets the sidequest stream and worktree to an explicit known-good tip (`-t`).
Plain `abandon` refuses when the sidequest has uncommitted work; `-f` discards
the sidequest and its work.
