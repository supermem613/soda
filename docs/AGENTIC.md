# Agentic workflow: a changelist per step

This is the inner loop for one coding agent (Copilot CLI, Claude Code, or any
harness that edits files turn by turn). For parallel work, run this loop inside
one sidequest per worker and let an integrator fold the sidequests back; soda is
multi-agent ready without becoming a task scheduler. The point is to remove the
git friction that shows up when agents make a long series of small, revisable
changes: branch churn, premature commits, lost intermediate states, and merge
noise on shared append-only files.

The model has one rule:

> **Snapshot every step as a portable pack. Submit once, at the end.**

Packs and recovery exports are explicit recovery artifacts. The journal is
forensic evidence; use it to diagnose a failure, then use the pack or recovery
export to restore the state you need.

A "step" is whatever unit you want to be able to rewind to — usually one
agent turn or one self-contained approach.

## Why pack-per-step instead of commit-per-step

Committing every turn pushes provisional work onto the branch, rewrites
history when a step is abandoned, and turns "undo the last approach" into a
rebase. Packing every turn keeps each step as an immutable, portable `.dpk`
archive that lives outside the branch:

- **Rewindable** — restore any earlier step without touching git history.
- **Portable** — a `.dpk` moves the step to another machine or another
  agent verbatim. Track it alongside your task notes and the step is reusable
  anywhere.
- **Cheap** — no commit, no push, no branch per attempt.

The branch only changes once, when the finished work is submitted.

## The loop

`soda` auto-discovers working-tree edits into the `default` changelist at the
start of every `sd` command. You never run `sd edit` first; just edit files,
then snapshot.

Before any of this, the repo must be adopted once. `sd init` (or `sd clone` /
`sd connect`, which adopt as their final step) creates the `.sd` workspace. No
other command creates it: on an un-adopted repo every command except `sd status`
fails loud with `run \`sd init\``, and `sd status` returns a git-only snapshot
flagged `initialized: false`. Run `sd init` at the top of the loop if the repo
is not already adopted.

```bash
# Step 1: pick a snapshot directory outside any repo (see "Where packs live").
STEPS=~/soda-steps/myproject
mkdir -p "$STEPS"

# the agent edits files for its first turn / approach, then:
sd pack default -o "$STEPS/01-add-parser.dpk"

# Step 2: the agent edits more files.
sd pack default -o "$STEPS/02-wire-cli.dpk"

# Step 3: ...and so on, one pack per step.
sd pack default -o "$STEPS/03-error-paths.dpk"

# Finish: land the whole thing as one commit.
sd submit -d "Add parser and wire it into the CLI"
```

`sd pack default` snapshots the `default` changelist: the original bytes are
HEAD, the changed bytes are the current working tree. Because `default`
accumulates across steps until you submit or revert, **each pack is a
cumulative restore point from HEAD through that step**, not a per-step delta.
That is exactly what you want for rewind: applying pack `02` restores the
tree to the end of step 2.

Name packs in sequence (`01-`, `02-`, …) and give each a meaningful slug.
The slug plus the pack's description is how you track what each step changed.

## Rewind to an earlier step

```bash
# Drop the current working edits, then restore the step you want.
sd revert -a
sd apply -f "$STEPS/02-wire-cli.dpk"
```

`sd revert -a` restores every opened file to its have-revision (HEAD).
`sd apply -f` then writes the snapshot from the pack into a fresh pending
changelist. The `-f` flag is required when the working tree no longer
matches the pack's base bytes, which is the normal case for a rewind.

`sd apply` only touches the paths contained in the pack. If a later step
added a brand-new file that the target step did not have, `sd revert -a`
already restored tracked files to HEAD, but an untracked add may remain on
disk. Delete it explicitly if a clean rewind needs it gone.

## Replay a step on another machine

A `.dpk` is the transport unit. Copy it (or record its path in your task notes)
and on the other machine:

```bash
sd apply "$STEPS/02-wire-cli.dpk"      # mints a new pending CL
sd apply -f "$STEPS/02-wire-cli.dpk"   # if HEAD differs from the pack base
```

Without `-f`, `sd apply` refuses any `edit` record whose target file does not
already match the pack's pre-image bytes, so you never silently apply a step
onto the wrong base. Pass `-f` to override and take the pack's content
verbatim.

## Undo after submit

Packs cover the pre-submit timeline. Once a change is submitted, reverse it
with:

```bash
sd revert <change>    # inverse of a submitted change, opened as a new pending CL
```

## Reconcile shared append-only state without merge noise

When several agents (or several machines) push to the same branch, ordinary
git pull/push produces false conflicts on append-only files — the eidos
`REPO_NOT_READY` race is the canonical example. Use:

```bash
sd pull               # reconcile inbound: union divergence, fast-forward the workspace
sd push               # publish the current stream, safely leasing a rewritten published stream
sd sync               # reconcile and publish the attached default stream in one step
sd sync -r upstream
```

`sd pull` and `sd sync` are divergence reconcilers, not the integrate-style
three-way merge. They fetch the upstream, fast-forward if you are merely
behind, and when the branch has diverged they:

- union append-only files whose base content is a byte-prefix of both sides,
- combine edits to disjoint paths,
- **abort loudly and change nothing** on a true same-path conflict.

`sd sync` then publishes the reconciled default stream with a fast-forward-only
compare-and-swap push, retrying against the remote if another writer won the
race first. `sd pull` stops before publishing and reports any local commits for
`sd push` (or `sd sync`) to land. `sd push` uses a fast-forward push for an
unrewritten stream and a protected `--force-with-lease` update when a published
named stream was rewritten. It fails loudly when the upstream has advanced.

The reconciled tip is fast-forwarded into your working tree, so after a pull or
sync the workspace matches the converged branch. Opened files block that
fast-forward unless you pass `-f`, so in-progress edits are never clobbered.
This is the friction removal eidos and agents rely on to keep a shared
append-only branch converged.

## Send a contained task to a sidequest

The loop above runs **in place**: the agent edits the main checkout and stacks
packs in `default`. For multi-agent work, or when a task should be **isolated** —
a contained feature, or a speculative approach you want off to one side and then
folded back in one clean step or thrown away — send it to a **sidequest** instead.
A sidequest is a named, disposable linked worktree bound to its own stream; it
shares the git object store and `.sd/`, so starting it and folding it back are
cheap local operations that never touch a remote.

```bash
# From the origin worktree. Forks a stream at the current HEAD and checks it out
# in its own directory. It does NOT carry pending edits — commit or shelf first.
sd sidequest start feature-x

# Work in the sidequest dir with the normal loop. An agent uses the returned
# path as its cwd, then packs per step and submits onto the sidequest stream.
cd "$(sd sidequest path feature-x | jq -r .data[0].path)"
# ...edit files; sd pack default -o "$STEPS/NN-slug.dpk"; sd submit -d "..."

# Fold back, refresh-first. Run finish from the ORIGIN worktree.
cd <origin-repo>
sd sidequest finish feature-x -n   # preview; also tells you if it is stale
sd sidequest finish feature-x             # 2-parent local merge commit, then prunes it
sd sidequest finish feature-x -d "feature-x: ship the parser"  # write a real subject and body
```

Pass `-d` so the merge commit lands with a subject describing the
change instead of the generated one. A batch finish refuses it.

Once a sidequest is published, `sd sidequest finish <name>` refuses it. The
terminal choices are `sd sidequest close <name>` after review or
`sd sidequest abandon <name>` to discard it.

If the origin moved while the sidequest ran, `finish` refuses until you refresh.
`sd sidequest refresh feature-x` brings the origin changes into the sidequest and
records any conflicts to resolve there (see [Resolve conflicts](#resolve-conflicts))
before you finish. Use `sd sidequest abandon feature-x` to drop the whole thing
without folding it back.

Inside a local-only sidequest, the stream lock keeps remote operations separate:
finish from the origin first, then publish from there. A PR-backed sidequest has
a recorded review binding; ordinary bound `sd sync` pulls only that source branch
and pushes the bound review branch, while the stream lock still guards unrelated
targets.

Full lifecycle, git mechanics, and where sidequests live: [`SIDEQUEST.md`](./SIDEQUEST.md).

### PR-backed sidequest pull and push

When the sidequest inherits a bound review stream, use the recorded binding
instead of treating every remote branch as interchangeable:

```bash
# In the PR-backed sidequest worktree:
sd pull                                     # bound source/review branch
sd sync                                     # ordinary bound pull + push
sd pull main                                # separate exact recorded PR target
sd conflicts -c                       # if branch divergence is reported
sd resolve <path> -u                 # or -i / -b
sd continue                                 # only after resolving reported conflicts
sd push                                     # argumentless push to the bound review binding
```

`sd pull` without an argument reads the bound source/review branch. Ordinary
`sd sync` pulls the stored bound source branch from the stored bound remote, then
pushes that same binding. It does not select the PR target. `sd pull main` is
separate and is allowed only when `main` is the exact recorded PR target for the
bound remote; a different branch or remote is rejected before fetch. Pulling that
target preserves the review branch binding. Clean divergence finalizes locally
in the pull command and leaves no opened transaction files. Only conflicts
require `sd resolve` and `sd continue`.

Use the executable command `sd push <branch> -t <target>` for explicit
target metadata. Supplying `-t` records explicit target provenance;
omitting it uses the repository default target and records repo-default
provenance. A successful push transitions an active sidequest to `published`;
published sidequests cannot finish locally. Use `sd sidequest close <name>` after
review or `sd sidequest abandon <name>` to discard it. An explicit recorded-target
pull may report `target-contained` as an allowed fast-forward; its following
argumentless `sd push` may make the review empty. If a bound `sd sync` conflicts,
resolve it and run `sd continue`; that finalizes and publishes the bound review
branch, so do not run `sd sync` again.

## Resolve conflicts

soda never resolves a conflict by silently picking a side. A conflicting
operation — a stream `sd merge`, a `sd pull` / `sd sync` that diverged, or a
sidequest `refresh` / `finish` — records **first-class conflict state** and stops
with your work intact. (A plain append-only or disjoint divergence still
auto-unions per the reconcile rules above; this state is what a *true* same-path
content conflict produces.) You resolve, then continue; nothing lands half-merged.

```bash
# After the operation reports a conflicted status:
sd conflicts -c                       # one record per conflict region
sd resolve <path> -u                 # or -i | -b
sd resolve <path> -c <id> -i   # take just one region
sd continue                                 # finalizes once everything is resolved
```

- Sides use stable role names: `current` (the side you are on), `incoming` (the
  side being folded in), and `base` (the common ancestor). Prefer the role flags
  in automation; they stay stable across operation types.
- `sd continue` refuses while any file or chunk is still unresolved — there is no
  partial finalize.
- `sd abort` discards the operation and restores the pre-transaction worktree, so
  the source work is never lost. For a sidequest refresh, abort leaves the
  sidequest intact and the origin untouched.

The full conflict model, per-operation transaction contract, and side-ref
semantics are in [`CONFLICTS.md`](./CONFLICTS.md).

## Inspect state

### Intra-file ownership and recovery

Use `sd chunks <file>` for current owner-region selections. Do not treat a
display hunk as one owner or restore other changelists with a raw checkout.
Re-edits inside a known region keep its owner. An `OWNERSHIP_UNRESOLVED`
refusal retains claims and evidence; inspect the full union and use the exact
complete-selection repair in the response when reassignment is intended.

`OWNERSHIP_CHANGED` means the prepared source changed. Read it again before
retrying. `OWNERSHIP_RECOVERY_REQUIRED` means an operation still holds custody.
Run `sd recovery scan` and resume its recorded command and arguments.
An in-flight merge can also resume with `sd continue` or `sd merge continue`.
Do not start a new mutation or clear the pending transition or carry journal.
An interrupted native Git rebase needs inspection before completion or abort.

Use `sd shelf restore <id> -c <cl>` directly beside live sibling/default regions.
Do not clear those regions with a checkout first. Overlap refuses before writes,
even with `-f`. Keep the shelf and retry the same request after an interrupted
write or pop. A kept shared restore can later be consumed with the same target.
Generic `sd apply` still refuses already-open paths. Shared-file shelf restore
is the supported composition workflow.

Pending writes use version 3. Normal commands automatically read pending
versions 1 and 2 with all changes in `default`. No doctor command is needed.
Compatibility decoding leaves the store unchanged; ordinary mutations write version 3.
Changelist metadata and submit protection are retained, but old chunk labels
are not reconstructed. Legacy carry state still requires `sd doctor fix`.
Do not mix old and new Soda writers.

```bash
sd opened        # files open in this workspace, grouped by pending CL
sd history       # stream-first history view for submitted changelists
sd journal       # inspect the local event journal and recovery metadata
sd describe <cl> # full description and file list of a changelist
```

## Where packs live

Write step packs **outside any repo working tree** — e.g. `~/soda-steps/<project>/`
(the examples set `STEPS` to this). Any location outside a git repo works.
soda's own per-repo state lives in `<repo>/.sd/` (a git-excluded sibling of
`.git`); your step packs are entirely separate from it, so nothing soda does
will touch them. Keep step packs out of `<repo>/.sd/` too — that directory is
soda's, not a scratch area.

Putting packs there (rather than inside the repo) avoids two real failure
modes:

- **Auto-discovery recursion.** soda auto-discovers untracked working-tree
  files into the `default` changelist (via `git status --untracked-files=all`).
  A `.dpk` written inside the repo would be swept into `default`, and the next
  `sd pack default` would pack the previous pack into itself — snapshots
  ballooning on every step.
- **Cleanup wipes checkpoints.** `git clean -fdx` deletes ignored files too, so
  an in-tree (even gitignored) snapshot directory gets erased by routine
  cleanup. Packs under `~/soda-steps/` survive.

If you have a reason to keep packs inside the repo anyway, you must add the
directory to `.gitignore` **before** the first `sd pack` (otherwise the first
pack is already auto-discovered into `default`), and accept that `git clean
-fdx` will delete them:

```gitignore
.sd-steps/
```

Storing under `~/soda-steps/` is the default recommendation precisely because it
needs neither precaution.

## Isolated steps (optional variant)

The loop above keeps everything in `default`, so packs are cumulative
snapshots — perfect for rewind. When you instead want each step to be an
**independently revertible** changelist (for example, disjoint workstreams an
agent should be able to drop one at a time), give each step its own numbered
changelist and pack that:

```bash
sd assign -c <cl> <files...>   # move this step's files into their own CL
sd pack <cl> -o "$STEPS/NN-slug.dpk"
```

A bare directory argument is rejected with a hint pointing at `dir/...`; `dir/...` selects the opened files under it.

This costs more bookkeeping and works against auto-discovery, so prefer the
cumulative-snapshot loop unless you specifically need per-step isolation.

## Collapse unpushed history (oversized blobs)

When GitHub (or another host) rejects a push because unpushed commits carry
blobs above the hard limit, do **not** hand-edit git history. Preview first,
then collapse the unpushed range onto the verified base while keeping the tip
tree:

```bash
sd stream compact -n
sd stream compact -d "drop oversized POR blobs from unpushed history"
sd push
```

Each successful compact writes a recovery ref under
`refs/sd/recovery/stream-compact/` and a sidecar under
`~/.sd/stream-compact-recovery/`. Workers need an explicit grant; integrators
still treat compact as destructive. Prefer `sd doctor` first — the
`oversized-publish-range` check is advisory and never auto-compacts under
`sd doctor fix`. Full object-history scrubbing (filter-repo class) stays out of scope.

## Full green gate (agents)

**`npm run ci` is the only full green gate** and the fastest complete test path in this repo:

```text
npm run ci
= npm run build          # lint + build:src + build:bundle  (once)
+ npm run prepare-tests  # compile tests once
+ full suite             # unit + component + contracts once
```

Rules:

1. Finish-ready, release, and “is it green?” mean **one** `npm run ci`. Not a second suite after it.
2. **Forbidden as proof:** full `test/contracts/**` lane, `npm run test:contracts`, or any contract-only glob, then `npm run ci`. That doubles real-git cost and does not add coverage the full suite already has.
3. **Allowed while coding:** after build/prepare, focused  
   `node test-results/compiled/test/run.mjs --precompiled <paths>`  
   for RED/GREEN on the files you touch.
4. **Ledger refresh:** use `test-results/soda-tests.json` from that single `npm run ci`, then  
   `node scripts/refresh-contract-ledger.mjs`.  
   Do not run a separate contract lane only to refresh the ledger.
5. Sidequest `finishCheck` already runs `npm run ci`. Do not pre-run another full suite “to be safe.”

`npm test` is not the ship gate: it runs `prepare-tests` then the precompiled suite, and its `pretest` rebuilds src, but it skips full lint and bundle.

## Summary

Repair is preview-first: use `sd repair -n` to inspect the plan, then run `sd repair` to execute it; add `sd repair -p` to publish the repaired tip after verification.

| Goal | Command |
| --- | --- |
| Preview a safe default-stream repair plan | `sd repair -n` |
| Execute a safe default-stream repair transaction | `sd repair` |
| Publish the repaired tip after verification | `sd repair -p` |
| Preview unpushed tip-tree collapse | `sd stream compact -n` |
| Collapse unpushed history (grant + `-d`) | `sd stream compact -d "..."` |
| Snapshot the current step | `sd pack default -o "$STEPS/NN-slug.dpk"` |
| Rewind to an earlier step | `sd revert -a` then `sd apply -f <pack>` |
| Replay a step elsewhere | `sd apply <pack>` (`-f` to override base) |
| Reconcile a shared branch (pull + publish) | `sd sync` |
| Reconcile inbound only | `sd pull` |
| Publish the current branch | `sd push` |
| Undo a submitted step | `sd revert <change>` |
| Isolate a contained task in its own worktree | `sd sidequest start <name>` … `sd sidequest finish <name>` |
| Resolve a conflict (any operation) | `sd conflicts -c`, `sd resolve <path> -u/-i/-b`, `sd continue` |
| Discard a conflicting operation | `sd abort` |
| Land the finished work | `sd submit -d "<summary>"` |

## Related docs

- [`SIDEQUEST.md`](./SIDEQUEST.md) — sidequest lifecycle, git mechanics, and layout.
- [`CONFLICTS.md`](./CONFLICTS.md) — first-class conflict model and per-operation transaction contract.
- [`STREAMS.md`](./STREAMS.md) — the stream model sidequests and reconcile build on.
- [`PACK-FORMAT.md`](./PACK-FORMAT.md) — the `.dpk` archive contract.
- [`SCENARIOS.md`](./SCENARIOS.md) — the core workflows these workflows serve.
- [`MULTI-AGENT.md`](./MULTI-AGENT.md) — running many agents on one repo (roles, isolation, fold-back).
