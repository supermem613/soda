---
name: sd
description: |
  Use when running version control in a soda-managed repo (one containing a `.sd/` directory): commit, stage, diff, sync, pull, push, stash, log, revert, inspect history, work with changelists, or start, review, and finish a sidequest. Prefer `sd` over raw `git` there, including soda-native pack, apply, and rewind. Does not apply in a plain-git repo with no `.sd/`; use git directly.
---

# sd — drive version control through soda, not git

In a soda-managed repo the day-to-day version-control loop runs through **`sd`**. It wraps
git, adds changelists (a multi-level git stage), a divergence-unioning
`sd pull`/`sd push`/`sd sync`, and DPK packs. Use raw `git` only as a desperate
bypass when `sd` has no command for the job.

sd-powered repos install managed local hooks under `.sd/git-hooks` so raw
`git commit` and `git push` fail with guidance to use `sd submit` or `sd push`.
Adoption is automatic: the next `sd` command that builds context re-points
`core.hooksPath` if another manager stole the slot. `sd status`, `sd doctor`,
and `sd hooks status` do not auto-reconcile; doctor names the next sd command
for stolen-path contention (`hooks-path-contention`). `sd doctor fix` restores
missing managed hook files. `sd uninit` is the clean public off-ramp: it restores
the prior hooks path when the live generation still matches, otherwise retains
the current path, and removes the repo `.sd/` workspace so the checkout returns
to plain Git.

An existing managed installation with missing original provenance cannot be safely repaired by recapturing the current `core.hooksPath`, which may name a managed dispatcher rather than the original user policy. `sd hooks status` and normal installation refuse this state. `sd doctor` reports missing or invalid provenance and managed-prior cycles without changing hooks or Git config, and lists affected worktrees. Restore intact original provenance if it is available.

If the original record is unavailable, explicitly select an existing user-hook
directory: `sd doctor fix -p <user-hook-directory> -o <new-external-backup.zip>`.
Both options require `fix` and must be supplied together. This invocation repairs
hooks only and captures a new baseline, not fabricated original history.
It discovers all shared worktrees, acquires pending and hook leases, streams a
new external ZIP, verifies its manifest and payload hashes, and rechecks source
state before surgical hook/config repair. It preserves user hooks, pending
work, named changelists, source files, index state, HEADs, refs, and bindings.
It refuses unsafe baselines or backup paths, an existing output file, missing
declared payloads, and busy leases. The backup parent must exist.
Enabled worktree-specific hook overrides or configuration includes are refused
before mutation. Their separate policy is preserved.

Read the `git-interlock` record in the normal `data` array. Successful recovery
reports `action: "repaired"`, `baseline`, `backup`, affected `worktrees`,
and `protected`/`verified` true. Failure exits 1 and reports retained backup
and remaining steps. Inspect partial repairs before retrying with a new output
file. Matching authenticated fresh baselines keep protection enabled across
worktree context changes, even when shared config selects another managed
dispatcher. Recovery does not run hooks, commit, push, install, or release.
Do not disable hooks, edit tokens, guess the original policy, or delete `.sd`.

If copied hook provenance names another repository, normal commands reject it.
Use `sd hooks rebind -o <external-backup-file>` only after checking the recorded
repository and prior hooks. It requires authenticated native or legacy metadata,
healthy enabled current managed hooks, and a consistent prior pointer. It saves
exact original bytes to a new file outside both repositories and Git metadata
before rebinding. It preserves hook protection and the configured prior-hook
location. Do not disable hooks or edit restoration tokens to get past admission.

The `.sd/` workspace is created by exactly one mechanism — the establishing verbs
`sd init`, `sd clone`, and `sd connect` (or `sd doctor fix`), which all route
through the shared `initializeOrAdopt` primitive. Every other command requires an
adopted repo and fails loud with `run \`sd init\`` until then. The one exception
is `sd status`: on an un-adopted repo it returns a git-only snapshot flagged
`"initialized": false` and creates nothing. If a command reports `run \`sd init\``,
adopt the repo once with `sd init` and retry.

soda command output is **JSON-only** — parse the `data` field. The only text
exceptions are `sd help` and `--help` usage screens.

## Resolving the mode from another skill

A skill that runs in many repos cannot assume soda. Outside an adopted repo only
`sd status` works; every other verb exits 1. Instead of probing by hand, run:

```
soda-vcs-mode [--cwd <path>]
```

It prints JSON with `mode` (`soda` or `git`), the repo facts from `sd status`
(`repoRoot`, `branch`, `head`, `upstream`, `remoteUrl`, `repository`, `ahead`,
`behind`, `clean`, `added`, `changed`, `deleted`, `opened`, `conflicts`), and a
`commands` map holding the mode-correct string for `status`, `diff`, `diffStat`,
`log`, `show`, `blame`, `stage`, `commit`, `push`, `branchCreate`, `branchSwitch`,
and `revert`. Both modes publish the same keys, so a caller names
`commands.commit` and never hardcodes a surface.

Exit 0 in any git repo, 1 outside one, 2 on usage error. Callers must fail closed
on a non-zero exit rather than assuming a mode.

Soda has no staging step: changed files are already opened into a changelist, so
`commands.stage` scopes a subset with `sd chunk` rather than mirroring `git add`.
`git credential fill` is authentication, not version control, and has no `sd`
equivalent; skills keep it as git in both modes.

Install the Rust-native resolver from the Soda workspace with
`cargo install --path xtask --locked --bin soda-vcs-mode`. Run its tests with
`cargo test --package xtask`. Use `--sd <native-sd>` to select an explicit
native binary instead of the workspace release or debug binary.

## Review control plane (`sd review`)

Human review UIs stay on their launchers:

- `sd vdiff` opens the browser review surface (detached worker + loopback HTTP).
- `sd tdiff` opens the terminal review surface.

Agents must not launch those UIs just to inspect a review. Use the agent control
plane instead:

```
sd review list
sd review show <sessionId>
sd review show <sessionId> -f <path-or-id>
sd review inbox [sessionId] [-t active|resolved|abandoned|waiting|claimed|idle]
sd review note [sessionId] -m <text> [-f <file>] [-l <line>] [-k <hunkId>]
sd review note <threadId> -s <sessionId> -m <text>
sd review navigate [sessionId] -f <file> [-l <line>] [-k <hunkId>]
sd review claim [threadId] [-s <sessionId>] [-r <rev>]
sd review release <threadId> -m <reason> [-s <sessionId>]
sd review reply <threadId> -m <text> [-s <sessionId>]
sd review resolve <threadId> [-m <text>] [-s <sessionId>]
sd review abandon <threadId> [-m <text>] [-s <sessionId>]
```

Sessions live under `.sd/review/sessions/<id>/` only while the UI process is
up (manifest, journal, structure, runtime). Closing vdiff/tdiff deletes the
session and all threads. Drain the inbox before the human closes the UI.
Structure is the default projection; full patch bodies are not loaded by
default (`-p` is reserved and currently reports not available). Output is the
normal soda JSON envelope with `command: "review"`, except `sd review mcp`,
which speaks MCP JSON-RPC on stdio (Copilot local server `sd-review`).

Each note thread is one work item with an ordered `messages[]` transcript:

1. Conversation status: `active` | `resolved` | `abandoned`.
2. Queue (derived): `waiting` (needs agent), `claimed`, or `idle` (active, last speaker agent, unclaimed).
3. CLI: `sd review note -m "..." -f path [-l n] [-k hunkId]` creates a thread.
4. CLI: `sd review note <threadId> -s <session> -m "..."` appends a human message.
   On resolved/abandoned threads this reopens status to `active`.
5. Browser vdiff: Shift+A posts through authenticated `/note` when a soda session is bound.
6. `note` never claims work. Agents `claim`, may `reply` multiple times, then
   `resolve` / `abandon`, or `release -m` to return ownership.

Navigate the live UI (no hang):

1. CLI: `sd review navigate -f path [-l n] [-k hunkId]`.
2. Returns immediately with `accepted` when the live runtime advertises `navigate`
   (vdiff worker or tdiff process), or `unavailable` when the surface cannot navigate.
3. The worker records `runtime/command.json` and best-effort POSTs `/navigate`.
   The browser polls `/live` for `pendingNavigate`, applies, and acks. Do not wait
   for UI apply in the agent turn.

When the user says **drain**, invoke skill `sd-review-drain` (`.claude/skills/sd-review-drain` and `.github/skills/sd-review-drain`). That skill is the short trigger. Do not require a long pasted prompt.

Thread drain (pull loop):

1. At review-turn start and checkpoints, run `sd review inbox -t waiting` (or `claim`).
2. `claim` takes the oldest waiting thread when thread id is omitted.
3. Read full `messages[]`, act, then `reply` (repeatable while claimed).
4. Close with `resolve` or `abandon`. Use `release -m` to return a claimed thread.
5. Claims do not auto-expire (lease duration is unmeasured). Ownership ends only
   on release, resolve, or abandon. Diff changes never auto-close a thread.
6. Do not hang waiting for annotations. Exit the turn when the waiting inbox is empty.
7. Public flags are single-letter only (`-s` session, `-t` state, `-r` rev, `-m` message, `-a` actor, `-f` file, `-l` line, `-k` hunk).

Lifecycle:

1. A live `vdiff`/`tdiff` runtime registers the session when a soda workspace exists.
2. Clean exit disposes the session (delete when no open tasks; suspend when open tasks remain).
3. Crashes leave residue for doctor: `sd doctor` reports `review-sessions`; `sd doctor fix` reclaims dead or malformed sessions and never kills a live pid or deletes an open-task journal.

Do not invent a second session store under loose `.sd-vdiff-*` diagnostic files.

## Diagnostic bundle workflow

When an `sd` command fails or behaves unexpectedly, run `sd report create`, read the returned zip path, then run `sd report inspect <zip>` and use that JSON summary before root-causing or escalating.

## Undo storage hygiene

Undo history is bounded oldest-first by `journal.undo.maxEntries` (default 50)
and `journal.undo.maxBytes` (default 1 GiB), while
`journal.undo.minEntries` preserves at least the newest 10 operations. Use
`sd config set journal.undo.maxEntries <count>` and the matching `maxBytes` or
`minEntries` keys to override the defaults.

`sd doctor` reports counts of unreachable undo snapshots and stale undo-history
temp files only when there is grace-expired residue to reclaim; a clean scan
emits no undo-hygiene record at all, and benign in-grace objects are never
flagged. The scan is count-only and never walks snapshot trees for an upfront
byte total. `sd doctor fix` revalidates under the undo writer and reclamation
lease, then deletes every grace-expired unreachable object in a single uncapped
pass, reporting the freed total as `reclaimedBytes` as it deletes. It emits a
record only when it reclaims something or the lease is busy, preserves reachable
and in-grace objects, and removes nothing when the lease is busy.

## Recovery for stale sidequest checkout markers

If a sidequest checkout marker is stale, use the sd-only recovery flow in
[Recovery cookbook](references/recovery.md). Start with `sd recovery scan` to
inspect the stale marker state, use `sd doctor` for repo-health checks, and run
`sd doctor fix` when the doctor output asks to restore managed state. When the
issue is a stale checkout marker, use `sd recovery fix` for the reset-then-clear
workflow.

## Failing-test stop rule

Do not finish a sidequest, submit a changelist, or otherwise land work while the
repo has known failing tests. Treat existing failures as the first task: reproduce
the failing test slice, fix or explicitly isolate the failure, and rerun the
smallest relevant test command before finishing or submitting unrelated work.

## Freeze verified work before widening scope

When a coherent slice is verified, freeze it before taking on follow-up work,
replans, cleanup, or adjacent fixes. If the user approved submit or auto-commit,
submit that slice first. Otherwise move every file in the verified slice into a
named changelist with `sd assign -c <cl> ...`, or pack it with `sd pack <cl> -o
<file>.dpk` when it needs to be portable. New investigation or repair work then
starts in a separate changelist.

This is mandatory after a phase-level verification, before a swarm replan, and
before trying a speculative fix that might need to be abandoned. Do not keep
layering unrelated attempts into `default` after a verified state exists.

## When you'd reach for git, use sd

| You'd reach for | Use instead |
| --- | --- |
| `git init` / adopt a repo | `sd init` (one-time; `sd clone` / `sd connect` adopt for you) |
| `git status` | `sd status` |
| `git add <f>` (stage) | nothing to stage — edits auto-track into `default`; use `sd assign -c <cl> <f>` to group them |
| `git commit -m "…"` | `sd submit -d "…"` |
| `git reset HEAD^` (take back the last local commit but keep its changes) | `sd unsubmit` for the current unpublished single-parent tip; use `sd unsubmit -a [-n]` for an unpublished range |
| `git commit --amend -m "…"` | `sd reword -d "…"` (reword the current HEAD commit); use `sd reword -c <cl> -d "…"` for a pending changelist description |
| `git diff` | `sd diff` |
| `git diff <a> <b>` / `git diff <a>..<b>` | `sd diff -i <a> -t <b>` |
| `git branch` (list lines of work) | `sd stream` (soda-owned lines of work) |
| `git switch -c <b>` (create line of work) | `sd stream create <name>` (fails if the stream already exists) |
| `git switch <b>` / `git checkout <b>` (switch line of work) | `sd stream switch <name>` (fails if the stream is absent); reach for raw git only for genuine git-branch interop |
| `git branch -d <b>` (delete a line of work) | `sd stream delete <name>` |
| `git branch -u origin/<branch>` (set upstream) | `sd stream bind origin/<branch>` (soda bind; does not write Git `@{u}`) |
| `git branch --unset-upstream` | `sd stream unbind` (on `default`, restores `remoteBranch` and reattaches the recorded repository default) |
| `git pull` (catch up / reconcile) | `sd pull` |
| `git fetch` (update remote-tracking refs only) | `sd pull -e` |
| `git push` (publish) | `sd push` |
| `git pull && git push` (sync a shared branch) | `sd sync` |
| `git stash` / `stash pop` | `sd shelf save [cl]` / `sd shelf restore [id]` |
| `git clean -fd` (remove untracked files) | `sd clean` (recovery `.dpk` written first; run `sd clean -n` to preview) |
| `git clean -fdx` (also remove ignored files) | `sd clean -x` |
| `git log` | `sd history` |
| `git log -- <path>` | `sd filelog "<path>"` |
| `git log -S <text> -- <path>` | `sd filelog -s "<text>" "<path>"` |
| `git log -L <start>,<end>:<path>` | `sd filelog -l <start>,<end> "<path>"` |
| `git blame <path>` / `git blame <rev> -- <path>` | `sd annotate "<path>"` / `sd annotate "<path>@<rev>"` |
| `git rev-parse HEAD` | `sd status` (read `data.summary.head`) |
| `git rev-parse --abbrev-ref HEAD` | `sd status` (read `data.summary.branch`) |
| `git rev-parse --show-toplevel` | `sd status` (read `data.summary.repoRoot`) |
| `git rev-parse <ref>` (ref → full sha) | `sd describe <rev>` |
| `git show <commit>` (message) | `sd describe <sha>` (accepts any SHA) |
| `git show <commit> --stat` / patch | `sd diff -c <sha>` |
| `git revert <commit>` | `sd revert <change>` |
| `git show <rev>:<path>` | `sd print "<path>@<rev>"` |

## Take back local submit(s)

Use plain `sd unsubmit` only for the current unpublished single-tip submit. It
moves the active attached branch or named Soda stream to HEAD's sole parent and
reopens the removed commit's add/edit/delete tree delta in one fresh pending
changelist. The command requires a completely clean starting state, refreshes
an authoritative bound remote before proving the tip is local-only, and refuses
root or merge commits.

Use `sd unsubmit -a [-n]` for an unpublished range. Range mode derives the
merge base of HEAD and the freshly refreshed authoritative upstream, so it also
works when the upstream has advanced. It accepts no positional base or long
alias. It supports merge-containing unpublished ranges, proves every removed
commit is unpublished, and preserves the aggregate base-to-tip tree delta. `-n`
previews the range without changing the repository; the exact preview form is
`sd unsubmit -a -n`, and `-n` requires `-a`. If the aggregate delta is empty,
the operation creates no changelist.

For a non-empty delta, read `data.changelist` from the JSON result and keep that
changelist to edit or resubmit the work. An empty delta returns a nullable
`data.changelist` and creates no changelist. To discard the reopened work as a
separate deliberate step:

```bash
sd revert -c <cl> -a
```

If `sd recovery scan` reports an incomplete unsubmit transaction, inspect its
recovery ref and run `sd unsubmit` again to resume the recorded operation.

`sd unsubmit -a -n` is read-only. Read `previewBlockers` in its JSON result as
the list of conditions that still prevent the real rewrite; a successful
preview does not authorize actual mutation. If the blocker is index-only
staged data, preserve it and do not claim that recovery proceeds by clearing
staged content. In that state, sidequest recovery and sidequest refresh remain
blocked, and actual unsubmit remains blocked.

## Stream binding for pull and push

`sd pull`, `sd push`, and `sd sync` operate on the current soda stream. The
push/pull pair is stream-bound, not checkout-bound. Before using one, run `sd status`
and confirm that the current stream is the intended bound stream. On `default`,
read three identities: `branch` is the attached git branch, `remote`/`remoteBranch`
is the soda bind, and `upstream` is Git `@{u}`. Do not pass a branch to
`sd push` or `sd pull` on `default`; those positionals refuse. Persist the soda
bind with `sd stream bind origin/<branch>` (first slash splits remote from
branch), then run argumentless `sd pull` then `sd push`. `sd stream unbind` on
`default` restores `remoteBranch`, reattaches the recorded repository default, and keeps `remote`.
Repositories without a recorded default fall back to git `init.defaultBranch`.
It refuses when that config key is missing. `sd doctor` does not retarget
a valid mismatched bind. For PR target reconciliation, read the target from the
recorded PR target metadata and name that stream explicitly; `main` is only a
common example, not a universal target. Never infer a PR target from a checkout
path or branch name. Named streams still use `sd push <branch>` to bind.

Local sidequests use `sd sidequest refresh` and `sd sidequest finish`; they do not use
generic pull or push. For a bound or published sidequest that needs PR target
reconciliation, read the recorded target metadata and follow [Sidequest target-pull
workflow](references/sidequest/target-pull.md). That workflow preserves the
sidequest's review binding and handles target conflicts. Do not perform an
unrestricted sidequest pull. Ordinary `sd sync` is allowed for a bound sidequest:
it reconciles and publishes only the bound source branch recorded for its remote
repository. If it conflicts, resolve it with `sd resolve`; `sd continue`
finalizes and publishes the bound source branch, so do not run `sd sync` again.
It never pulls the PR integration target; use the explicit target-pull workflow
instead.

For sidequest discovery and review, use the built-in sidequest workflow:
- `sd sidequest list` to list active sidequests (includes opaque `metadata`).
- `sd sidequest metadata <name> -p k=v` / `--if-match k=v` / `--clear` to update the bag.
- `sd sidequest path <name>` to locate an active sidequest.
- `sd sidequest review <name>` to review an active sidequest.
- `sd sidequest finish <name> -n` to preview the finish flow before acting.
- Finish runs from the origin worktree or from inside the sidequest; batch a whole repo with
  `sd sidequest finish -a` or `sd sidequest finish -o <id>` (co-based entries are
  auto-refreshed; a conflicting refresh yields a `needs-refresh` receipt and the batch continues).
- Run `cargo xtask ci` manually before a native sidequest fold. The native core cannot
  launch configured finish-check processes and blocks a required process. `--force`
  records a bypass, not a passing check. See [Sidequest finish workflow](references/sidequest/finish.md).
- When `sd sidequest finish <name>` succeeds, use the receipt to confirm the merge commit it
  created for that sidequest. Never claim a sidequest is finished from an in-flight
  Atrium operation, a submitted sidequest commit, or a clean `sd status` alone. First inspect
  the terminal finish result, then confirm `sd sidequest list` no longer reports that
  sidequest as `active` and that any remaining entry is `orphaned` with `mergedCommit`.
- `sd sidequest history` for recent finished sidequests.
- `sd sidequest inspect <mergeCommit|name>` to inspect finished sidequests.

For read-only archaeology on any commit by SHA, see
[Inspecting history](references/history-inspection.md). Never fall back to raw
`git log`/`git show`/`git diff <sha>`.

## Pack / apply / rewind — the soda-native moves git lacks

A DPK pack is a portable `.dpk` snapshot of a changelist or a sidequest's net changes. It lives outside the
branch, so checkpointing, rewinding, or shipping an approach never rewrites
commits.

| Goal | Command |
| --- | --- |
| Checkpoint the current step | `sd pack default -o ~/.sd/steps/<proj>/NN-step.dpk` |
| Back up an active sidequest | `sd pack -s <name> -o <external-file.dpk>` |
| Back up the current registered child | `sd pack -s . -o <external-file.dpk>` |
| Unpack / apply a snapshot | `sd apply -f <step.dpk>` |
| Rewind to an earlier step | `sd revert -a && sd apply -f <step.dpk>` |
| Back up / ship a step to another machine | copy the `.dpk`, then `sd apply` it there |

Sidequest export includes submitted changes, all pending changelists, and raw
nonignored edits, with one net record per path. It preserves source HEAD, refs,
index, pending state, and chunk ownership. Use a new output file in an existing
directory outside all source worktrees and Git metadata. Restore with ordinary
`sd apply` at the reported base with matching checkout bytes. This does not
back up history, ignored untracked files, ownership, shelves, undo, or modes.
Unsupported changes and detected capture races fail explicitly. DPKs have no
100-file limit; version-7 archives need an upgraded reader.

## Stacked changes — one changelist per step

soda has no mark-for-edit step. Edit, add, or delete files normally and they
auto-track into the `default` changelist. Keep each agent turn isolated in its
own named changelist by moving its files there with `sd assign -c <cl>`, so the
step can be reverted, packed, or submitted on its own:

```bash
# Edit files normally; auto-discovery opens them in the default changelist.
sd assign -c step-1 src/a.ts   # group step 1's files
sd assign -c step-2 src/b.ts   # group step 2's files
sd revert -c step-2 -a         # drop just step 2
sd pack step-1 -o step-1.dpk   # snapshot just step 1
sd submit -c step-1 -d "…"     # land just step 1
```

When a new request arrives while other work is already in progress, move the new
request's files into their own changelist before continuing. Keep unrelated
fixes, instruction updates, and generated artifacts out of the active test-fix
or feature changelist so phase commits and rollbacks stay clean:

```bash
sd status
sd assign -c skill-instructions .claude/skills/sd/SKILL.md
sd assign -c test-fix src/runtime.ts
sd submit -c test-fix -d "Fix failing tests"
```

## Shelve changes to switch context

Use shelves when you need to put pending work aside, do something else, and come
back later. A shelf is a local DPK snapshot under `.sd/shelves/<id>.dpk`, keyed
by an immutable shelf id (`s-…`) that `shelf save` prints.

```bash
sd opened
# One-way: archives the change, restores the working tree, drains the CL, and
# prints the new shelf id. No manual revert needed.
# Omitted cl uses the non-empty default CL, else the sole non-empty pending CL.
sd shelf save
# Or pass an explicit CL when more than one non-empty pending CL exists:
sd shelf save local-serial-runner

# Do the interruption work, then restore the shelf by id when ready. Restore
# pops the shelf by default; pass --keep to apply without consuming it.
# Omitted id uses the sole shelf when exactly one exists.
sd shelf list
sd shelf restore
# Or pass an explicit id when multiple shelves exist:
sd shelf restore s-3k9q2x7t0p
```

`shelf save` is a one-way transform: it writes the shelf, restores the working
tree to have-rev, and drains the pending CL, so nothing is left behind and the
CL is no longer open. Run it once per changelist shown by `sd opened`. When `cl`
is omitted, soda uses the non-empty default CL, else the sole non-empty pending
CL, and refuses with candidates when that is ambiguous. Address a shelf by the
id from `sd shelf save` or `sd shelf list`; the source change name is kept only
as descriptive metadata. When `id` is omitted on `shelf restore` or
`shelf show`, soda uses the sole shelf and refuses when zero or many shelves
exist. Use `sd shelf show [id]` to inspect a shelf and `sd shelf delete <id>`
to discard one without restoring (`delete` always needs an explicit id).

## Performance breakdown

soda has a universal, opt-in perf breakdown for every `sd` command. It is off by
default with negligible overhead. Enable it per invocation or per repo:

```bash
sd status -z                     # capture; report under <repo>/.sd/perf/
sd dev perf on                       # sticky: capture every command in this repo
sd dev perf status                   # report whether capture is on
sd dev perf off                      # turn the sticky toggle off
```

The report is JSON (`schemaVersion` 1) with `phases` (timed spans) and `events`.
Look at `runtime:build-context` / `runtime:command` for end-to-end cost and
`git:<verb>` spans for git-op cost. stdout stays JSON-only; the report path is
echoed to stderr. `sd vdiff` no longer has its own `--perf` flag — use the
global or the toggle. See [Performance breakdown](https://github.com/supermem613/soda/blob/main/docs/performance.md).

## Discover the surface

`sd schema` emits the full machine-readable catalog of every command, flag, and
output shape. `sd help <command>` shows per-command help. Trust those over this
cheat sheet when in doubt.

## References

- [Inspecting history (any commit, any author)](references/history-inspection.md)
- [Conflict and sidequest workflow](references/conflict-workflow.md)
- [Recovery cookbook](references/recovery.md)
- [Sidequest workflows](references/sidequest/README.md)
- [Performance breakdown](https://github.com/supermem613/soda/blob/main/docs/performance.md)
