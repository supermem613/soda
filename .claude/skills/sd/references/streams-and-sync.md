# Streams, adoption, and remote sync

Every worktree in soda is always on a **stream**. The reserved `default` stream
is the base stream and the only stream backed by an attached Git branch. Named
streams remain detached lines of work and never create local Git branches.

## Setup, adoption, and off-ramp

The `.sd/` workspace is created only by the establishing verbs (`sd init`,
`sd clone`, `sd connect`) or `sd doctor fix`. Every other repo-scoped command
fails loudly with `run \`sd init\`` until adopted, except `sd status`, which
returns a read-only Git snapshot flagged `"initialized": false`.

```text
sd init [path]                                # adopt a directory or existing Git repo
sd clone [-b <branch>] [-m <count>] <remote> [path]
                                              # clone and adopt; -b selects branch & binds default; -m limits the commit count (shallow)
sd connect <remote> [path]                    # connect an existing repo to a local or bare remote and adopt
sd uninit                                     # remove managed hooks + .sd/ and return cleanly to plain Git
```

`sd uninit` restores the prior `core.hooksPath` when the live hook generation
still matches; otherwise it retains the current hooks path.

## Stream lifecycle (`sd stream`)

```text
sd stream                         # list streams and show the active stream
sd stream create [-k] <name>      # create a named stream and switch onto it (fails if it exists)
sd stream switch [-k] <name>      # switch onto an existing stream (use `default` to return to base)
sd stream delete [-k] <name>      # delete a named stream (switches to `default` first if active)
```

- `-k` skips repo lifecycle hooks (`post-checkout`) for that single command.
- Switching between streams at the **same commit** preserves staged, unstaged,
  and added files. Switching to a **different commit** refuses dirty files
  before checkout.
- Reach for raw `git switch`/`git checkout` only for genuine Git-branch interop.

## Stream binding (`sd stream bind`, `sd stream unbind`)

`sd pull`, `sd push`, and `sd sync` are **stream-bound**, not checkout-bound.
Always check `sd status` before pulling or pushing.

On `default`, read three distinct identities from `sd status`:

| Field | Meaning |
| --- | --- |
| `branch` | Attached Git branch |
| `remote` / `remoteBranch` | Soda stream bind |
| `upstream` | Bound remote tip (Git `@{u}` on unadopted repos) |

```text
sd stream bind [-k] <remote>/<branch>   # persist soda bind (first `/` splits remote from branch)
sd stream unbind                        # on default: restore remoteBranch from git init.defaultBranch; on named: clear remoteBranch
```

- `sd stream bind` changes remote metadata only: it does not fetch or alter
  `HEAD`, staged content, local files, unpublished commits, or Git `@{u}`.
- On `default`, do **not** pass a branch positional to `sd pull` or `sd push`
  (they refuse and point at `sd stream bind`). Bind first, then run
  argumentless `sd pull` / `sd push` / `sd sync`.
- On `default`, `sd stream unbind` keeps `remote`, restores `remoteBranch` from
  Git `init.defaultBranch`, and reattaches the recorded default (refusing if
  `init.defaultBranch` is missing).
- `sd doctor` does not treat a valid mismatched soda bind as a defect and
  `sd doctor fix` does not retarget it.
- For PR target reconciliation, read the target from recorded PR metadata and
  name that stream explicitly. Never infer a target from a directory or branch
  name.

## Compacting unpushed commits (`sd stream compact`)

Collapse unpushed commits on the current stream onto a verified base tip while
preserving the exact tip tree bytes:

```text
sd stream compact -n                               # preview without rewriting
sd stream compact -d "<reason>"                    # collapse onto upstream / lastPushedTip
sd stream compact -d "<reason>" -r <rev>           # collapse onto an explicit verified base tip
sd stream compact -d "<reason>" -t <bytes>         # override oversized-blob scan threshold
```

`-d <text>` is required unless previewing with `-n`.

## Inbound pull (`sd pull`)

```text
sd pull                        # reconcile current stream against its bound remote branch
sd pull -e                     # fetch remote-tracking refs only; leave HEAD and worktree untouched
sd pull -n                     # preview without applying or creating a backup
sd pull -M merge               # default stream: join with a merge commit, not the default rebase
sd pull -R <remote>            # select remote (default: origin)
sd pull -k                     # skip lifecycle hooks (post-merge), never backups or safety checks
sd pull <branch>               # named stream only (or exact recorded PR target on a bound sidequest)
```

### Diverged default stream (rebase or merge)

- When `default` and its remote both have new commits, `sd pull` and `sd sync` replay the
  unpublished local commits on the remote tip (`status`, or `pullStatus` for sync, is `"rebased"`). Commit IDs
  change; use `rewrittenCommits` to map old to new. `recoveryRef` holds the old tip.
- `-M <rebase|merge>` overrides `pull.integrationMode` once, on both commands.
  Named streams ignore the setting. Bound named streams merge.
- A refusal changes and publishes nothing and gives `detail.code` (`conflict`,
  `published-commit`, `merge-commit`, `already-applied`, `dependent-stream`, ...).
  There is no transaction to continue or abort. Follow `hint`. Use
  `-M merge` to resolve a conflict with `sd resolve` and `sd continue`.
- Preview with `sd pull -n` or `sd sync -n`: `replay` lists the commits, `blocked` gives the reason.

### Force pull with automatic backup (`sd pull -f`)

```text
sd pull -f -n                  # preview force-pull plan without backup or mutation
sd pull -f                     # back up local work, then adopt the exact bound remote tip
```

- Backs up local commits, distinct staged and unstaged content, untracked files,
  and pending metadata before replacing the current stream with its bound remote
  tip without merging.
- Backup failure stops replacement. Requires an existing bound branch and
  accepts no branch positional.
- Leaves `default` attached and named streams detached; moves no other branch.
- The JSON output returns `backup` and `recoveryCommand`. To restore the saved
  work in the same repo from the same clean stream, run
  `sd recovery import -i <backup>` (see [Recovery cookbook](recovery.md)). Keep
  the ZIP and its Git recovery refs in this repository; the ZIP is not a
  portable copy of Git objects.

## Publishing (`sd push`)

```text
sd push                                 # publish current stream using its stored bind
sd push -n                              # preview without pushing
                                        # live returns remoteTip; absent remote branch omits it
sd push -R <remote>                     # select remote (default: origin)
sd push <branch>                        # bind and publish a named stream (refused on default)
sd push <branch> -t <target>            # publish named stream with explicit PR target provenance
sd push -f                              # leased force push (freshly fetched remote-tip lease)
sd push -e <oid|none>                   # caller-verified expected remote-tip lease
sd push -s <oid> -e <oid|none>          # pin both local HEAD and remote tip
sd push -b <branch>                     # verify the stream binding before fetch/push
sd push -b <remote>/<branch>            # same guard, with the remote named
sd push -E <id>                         # require the inspected push destination
sd submit -p [-s <oid>] [-e <oid|none>] [-b <remote>/<branch>] [-E <id>]
```

For a scoped submit, `sd files -s -p -T <file|-> [-0]` can replace separate
status and push preview calls. Review `files[].owners` and use `sd chunks`
for shared files. Pass the same literal list to `sd submit -p` with
`-s <head> -b <remote>/<remoteBranch> -e <remoteTip> -E <pushEndpointId>`.
Use `-e none` for a null tip. Stop if the ID is null. The guards do not
lock file contents or ownership. Add `-B` to `files -s -p` to require a stored
binding or configured branch tracking instead of inferring `origin`. To guard
the edits themselves, use the [submit preview and approval token](changelists-and-commits.md).

For a mixed retry, run `sd files -s -p -B -H -T <file|-> [-0]`. Compare
`files` and filtered `commits` from one live read. Do not clear a deletion
if `remoteExists` is true, even if preview reports `alreadyAbsent`. Omit
`-H` if you do not need history. `unbound` and `inspectionFailed` in
`detail.code` are failures, not evidence of an absent destination.

To publish only to the destination you reviewed:

1. Inspect `sd push -n` (`data[0]`) or live `sd history -u` (`data`). Check
   `pushEndpoint` for display. Save `pushEndpointId` from the same result as
   the source and tip. If the ID is missing or null, stop. Do not substitute
   the URL or omit the guard. An SSH path relative to a user's home directory
   has no ID. Use an absolute path supplied by the repository host and inspect
   it again.
2. For an existing commit, run
   `sd push -s <head> -e <tip|none> -b <remote>/<branch> -E <id>`.
   For pending edits, pass the same guards to `sd submit -p` instead.
   Preview calls the source `commit` and the tip `remoteTip`. History uses
   `head` and `base`. Use `sd history -u -t -b <remote>/<branch>` to inspect
   either branch state in one call. If `destinationExists` is true, use
   `-e <base>`. If false, use `-e none`.
3. On an endpoint mismatch, inspect the destination again and verify the change
   before using a new ID. If `detail.submit` exists, retry only the push with
   `-s` set to `detail.submit.commit`.

- `sd push -e <oid|none>` supplies the caller-verified expected remote tip.
  A normal push enforces fast-forward ancestry without `-f`; on drift or a
  changed remote tip, it fails closed. `<oid|none>` means a full OID or `none`
  for an absent expected remote branch tip.
- `sd push -b <remote>/<branch>` verifies the stream binding before fetch/push.
  It refuses unless the binding matches the supplied remote and branch.
- `-E` checks the Git address after URL rewrites, before server redirects.
  It blocks HTTP(S) redirects to other hosts. A redirect can still change the
  path or port on the same host by default. Set `soda.noRedirects=true`
  in Git configuration before inspection to reject all HTTP(S) redirects
  for publication. This mode uses direct smart HTTP without native credential
  callbacks. Inspect again if the policy changes. Prefer the final URL.
- For a local path or `file://` URL, check the resolved directory on a
  mismatch. A link can point to a different directory without a URL change.
  Guarded writes (`-s`, `-e`, `-b`, `-E`, or `push -f`) require Git on `PATH`
  and run the destination's receive hooks. Unguarded local writes use
  libgit2 and do not run those hooks. Do not drop a guard to retry.
- `sd push -n` and `sd history -u` inspect the same single push destination.
  They report `pushEndpoint` without credentials and do not update tracking
  refs or `FETCH_HEAD`. Preview omits `remoteTip` for an absent branch.
  Multiple push destinations are rejected. Pull and `files -s -u` still use
  the fetch URL.
- `-s <oid>` requires a full, nonzero 40-character hexadecimal local HEAD.
  For `submit -p`, this is the parent. Soda checks the commit scope and
  remaining opens before it pushes the new commit. If the push fails, read
  `detail.submit` and verify the destination before retrying.
- `sd push -f` is **not** a blind force push: it checks a freshly fetched
  remote-tip lease and refuses if the remote moved before publication. Push
  policy (`push.blocked`) and hooks still apply.
- When `-t <target>` is omitted on a named stream push, repository-default
  target provenance is recorded.
- Pushing an active sidequest transitions it to `published` (use
  `sd sidequest close` or `sd sidequest abandon` afterward; see
  [Sidequest target-pull workflow](sidequest/target-pull.md)).

## Reconcile and publish (`sd sync`)

```text
sd sync                 # pull then push current bound stream
sd sync -n              # preview without applying
sd sync -M merge        # default stream: join with a merge commit, not the default rebase
sd sync -R <remote>     # select remote (default: origin)
sd sync -f              # force overwrite of local changes
sd sync -k              # skip lifecycle hooks for this run
```

- Works on attached `default` (using the soda bind) and on any bound named
  stream (including PR-backed sidequests, where it reconciles and publishes only
  the bound source branch—never the PR integration target).
- An unbound named stream refuses until bound with `sd push <branch>`.
- If `sd sync` returns `status: "conflicted"` (merge mode), resolve with
  `sd resolve` and run `sd continue`. It completes the merge but never
  publishes it (`published: false`). Check the result, then run `sd push`.
- If the error says that the push failed because the remote moved, nothing is
  lost. Run `sd sync` again.

## Safe default-stream repair (`sd repair`)

Preview or execute a safe `default`-stream divergence repair transaction:

```text
sd repair -n     # preview the repair plan without opening a durable transaction
sd repair        # execute safe default-stream repair locally
sd repair -p     # verify and publish the repaired tip (blocked if push.blocked is true)
```

Refuses with `branch-safety` if `HEAD` is detached or attached to a different
branch than the bound target.
