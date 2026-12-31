# Streams: stream-first lines of work

This document explains **streams** and the `sd history` smartlog. It is the
companion to the stream-first workflow in [`SCENARIOS.md`](./SCENARIOS.md).

---

## The one-paragraph mental model

A worktree is always on a stream. The reserved `default` stream is the base
stream; it is not a no-stream state. `default` is the only stream that may be
backed by a git branch, with HEAD attached, and that branch is an implementation
detail of the default stream's binding. Named streams remain detached lines of
work. `sd status`, `sd history`, `sd pull`, and `sd push` operate from the
current stream context. `sd sync` reconciles and publishes the current stream:
the attached `default` stream, or a bound named stream from any
worktree. `sd stream switch default` returns to the base stream.

---

## Stream-first command behavior

- `sd stream bind <remote>/<branch>` changes remote metadata only. It does not
  fetch or change HEAD, the index, local files, or unpublished commits. The first
  slash separates the remote from the branch. The branch can be new. Bind and
  then run `sd push` to publish local work. Bind and then run `sd pull` to
  reconcile with existing remote work. Normal pull can merge or report conflicts.
- `sd pull -f` backs up local commits, distinct staged and unstaged content,
  untracked files, and pending metadata, then replaces the current stream with
  its bound remote tip without merging. Backup failure stops replacement.
  The current local branch stays attached on `default`. Named streams stay
  detached. No other local branch is moved. `-n` previews without a backup or
  local replacement. `-e` remains fetch-only. Force pull accepts no branch
  override and requires an existing bound branch.
- The force-pull result includes `backup` and `recoveryCommand`. To restore the
  saved work, use `sd recovery import -i <backup>` from the same clean stream
  and worktree. Save new edits and later commits before recovery. Keep the ZIP
  and its Git
  recovery refs in this repository. The ZIP is not a portable copy of Git
  objects. Recovery keeps other streams created after the backup.
- `sd push -f` permits a history rewrite with a freshly fetched remote-tip lease.
  It refuses if the remote tip changes before publication. This is not a blind
  force push. Existing push policy and hooks still apply. Normal pull, push, and
  sync keep their existing behavior.
- `sd push -e <oid|none>` supplies a caller-verified expected remote tip. Without
  `-f`, push enforces fast-forward ancestry and fails closed on lease drift.
- `sd push -b <remote>/<branch>` verifies that the stream binding matches the
  supplied remote and branch before fetch/push.
- `sd push -n` and live `sd history -u` inspect the effective push address
  after Git URL rewrites. They return `pushEndpoint` for display and
  `pushEndpointId` for `-E`. Neither updates tracking refs or `FETCH_HEAD`.
  For an absent branch, preview omits `remoteTip` and history returns `base: null`.
- `sd push -E <id>` requires the same Git address, even if another destination
  has the same branch and tip. It does not check server identity, credentials,
  binding, or commit. Without `-E`, the earlier inspection does not constrain
  the address.
- For HTTP and HTTPS, `-E` blocks redirects to another host during inspection
  and transfer. The ID covers the address before server redirects. A redirect
  can still change the path or port on the same host. Use the final URL when
  possible. For SSH, use an absolute repository path. A path relative to the
  account's home directory has no ID.
- For local paths and `file://` URLs, the ID uses the resolved filesystem path.
  Soda decodes a file URL before resolving links and `..`. If a link points
  to a different directory, `-E` rejects the old ID.
- `sd submit -p` checks `-E` before making the local commit and again before
  transfer. An initial mismatch leaves the edits pending. If the push fails
  after the commit, `detail.submit` identifies the local commit. Verify the
  destination and tip again. Retry only the push.
- `sd clone -b <branch> <remote> [path]` starts on the selected branch and binds
  the default stream to it. Without `-b`, clone records the checked-out branch
  and its Git upstream as the default stream's baseline and remote binding.
  `sd init` and `sd connect` also adopt an existing default branch's upstream
  when no Soda remote binding is recorded. Explicit Soda bindings take priority.
- `sd status` and `sd history` always report the current stream identity first.
  On `default`, `sd status` shows three identities: `branch` (attached git
  branch), `remote`/`remoteBranch` (soda bind), and `upstream` (the bound remote
  tip). `ahead` and `behind` compare the current tip with that bound upstream.
  For older workspaces without a default binding, status reads the default
  branch's Git upstream without changing workspace metadata. Stream operations
  that save this binding use the same target. Named local streams stay unbound.
  Full `sd status` also reports `data.sidequests` with repository-scoped `name`,
  `state`, and `path` records. `sd status -s` keeps its summary-only shape and
  skips this registry read. Un-adopted repositories fall back to Git `@{u}` and
  report an empty sidequest array.
- `sd push` and `sd pull` operate from the current stream context. On the
  reserved `default` stream they stay argumentless and use the soda remote bind.
  Change that bind with `sd stream bind <remote>/<branch>` (first slash splits
  remote from branch). `sd stream unbind` on `default` sets `remoteBranch` from
  git `init.defaultBranch` setting and keeps `remote`. It changes metadata only.
  Named streams
  still clear `remoteBranch`. Neither writes Git
  `@{u}`. `sd push <branch>`
  and `sd pull <branch>` on `default` refuse and point at bind.
- Successful publication records the published `refs/heads/<branch>` in PR
  `sourceRef`, not the local stream ref or the attached checkout branch.
  `lastPushedTip` and `pr.lastSeenRemoteTip` retain the actual published OID.
  PR `boundAt` and `updatedAt` use UTC ISO timestamps with milliseconds.
  Later publication preserves an existing `boundAt` and PR target provenance,
  and refreshes `updatedAt`. A timestamp-free record remains readable without
  repair. Its next successful publication starts the binding timestamp then,
  rather than inventing an earlier binding time. Failed publication preserves
  the binding metadata.
- `sd doctor` does not treat a valid soda bind that differs from the attached
  branch as a defect, and `sd doctor fix` does not rewrite it.
- `sd doctor` reports a detached `default` HEAD. `sd doctor fix` reattaches
  it to the recorded default local branch only when that branch points to the
  same commit. It preserves staged, unstaged, and untracked files and the remote
  binding. A missing branch or a different branch tip remains an explicit issue.
  Healthy named streams remain detached and need no attachment repair.
- `sd sync` reconciles and publishes the current stream. On the attached
  `default` stream it uses the soda bind, not a positional branch name. A bound named stream
  uses ordinary `sd sync` from any worktree, including the main worktree, to pull
  its stored source branch and push it back; PR-backed sidequests use the same
  path. An unbound named stream still refuses: bind it with `sd push <branch>`
  first. On `default`, bind with `sd stream bind` instead.
- `sd stream switch default` switches the workspace back to the base stream and
  re-attaches HEAD to that stream's backing branch.
- Switching between streams at the same commit changes only HEAD attachment
  and the active stream identity. It preserves staged, unstaged, and added
  files, including when the stream-state write fails and attachment is rolled
  back. Switching to a different commit refuses pending changelist files or
  uncommitted index/worktree changes before checkout.
- `sd stream delete <name>` returns to `default` when deleting the current named
  stream. If `default` has no explicit soda bind, deletion applies the normal
  default unbind restoration from `git init.defaultBranch`; an explicit default
  bind is preserved.

### PR-backed sidequest loop

A PR-backed sidequest starts from a stream whose branch binding records the
review branch, bound remote, and exact PR target. The sidequest may use the
remote through guarded stream commands while local-only sidequests remain
refresh-first:

```bash
sd pull                                     # argumentless bound-branch pull
sd pull main                                # exact recorded PR target from the bound remote
sd conflicts -l                       # if branch divergence is reported
sd resolve <path> -r mine            # or -r other / -r base
sd continue                                 # only after resolving reported conflicts
sd push                                     # argumentless push to the preserved review binding
```

The explicit target is not free-form: `main` must be the exact recorded PR
target, and a different branch or remote is rejected before fetch. The target
pull does not replace the review branch binding, so the argumentless pull and
argumentless push continue to use the bound review branch. An explicit
`sd push <branch>` remains a normal explicit target operation; it is not rejected
by this safeguard, but it is outside the binding-preserving loop.
The allowlist is stream metadata, so it applies in the main worktree and in
sidequest worktrees alike.

Ordinary `sd sync` on a bound named stream pulls the stored source branch from
the stored remote, then pushes that same binding from any worktree. A PR-backed
sidequest uses this same path through its bound source and review branches. It
does not select the recorded PR target. For a local-only sidequest, keep
`sd sidequest refresh` distinct from the origin-side `sd sidequest finish` and
do not use the remote sync loop.

## Why streams exist

In git, the **branch is the workspace**. To keep two independent lines of work
you must create and switch branches; a wrong checkout strands your edits; and
every parallel effort forces branch ceremony into the daily loop. Streams let a
normal day use streams and changelists instead:
you see streams and changelists; branches stay out of sight, and the current
model uses `sd rewind` / `sd revert` for path-level and submitted-change rewinds
instead of a branch-navigation surface.

---

## Three layers: stream vs changelist vs branch

soda has three distinct concepts. Keeping them straight is the whole game:

| Layer | What it is | Committed? | Visible in `git branch`? |
| --- | --- | --- | --- |
| **Branch (default-stream binding)** | The git branch that backs the reserved `default` stream; HEAD stays attached here | yes | yes |
| **Stream** | The current work context. `default` is the reserved base stream; named streams are detached lines of work | yes | **no** |
| **Changelist (CL)** | An *uncommitted* grouping of working-tree changes | **no** | n/a |

- A **changelist** lives *inside whatever stream you're currently on*. It's the
  uncommitted unit (down to chunk granularity — see [`DIFF.md`](./DIFF.md)).
  `sd submit` turns a CL into a commit **on the current stream**.
- A **stream** is the chain of those commits. It is anchored by a git ref under
  `refs/sd/streams/`, which is **not** a branch, so it never shows up in
  `git branch`, VS Code's branch picker, or an explicit raw-git branch checkout.
- A **branch** is the implementation detail for the default stream's binding,
  not a separate work state. The special `default` stream is the base stream;
  named streams are not branches at all.

So: **CLs are what you're editing now; the stream is where your commits go;
branches are a backing detail for the default stream.**

---

## How streams map to git (the honest mechanics) ✅

soda is a thin layer over git, so a stream is a real git construct — just not a
  separate branch state.

- **A named stream is `refs/sd/streams/<name>` with a detached HEAD.** When you
  switch to `feature-x`, soda points `refs/sd/streams/feature-x` at the current
  commit (the fork point) and checks it out with a **detached HEAD**. Because the
  ref lives under `refs/sd/` and not `refs/heads/`, git never lists it as a
  branch. That invisibility *is* the branch-hiding mechanism.
- **The `default` stream is the reserved base stream.** It may be backed by a
  git branch binding, and soda keeps HEAD attached there. The backing branch is
  the implementation detail of that default-stream binding.
- **`sd submit` advances the stream's ref.** On a named stream it CAS-advances
  `refs/sd/streams/<name>` and moves the detached HEAD to the new commit; the
  base branch is **untouched**. On `default` it advances the bound branch as it
  always has.
- **A named stream requires a detached HEAD; `sd doctor` repairs a stray attachment.**
  If a worktree's current stream is a named stream while HEAD is attached to a git
  branch, `sd submit` targets `refs/sd/streams/<name>` while `sd sync` reconciles the
  attached branch, so the two never converge. `sd doctor` reports this as
  `named-stream-attached-head`, and `sd doctor fix` rebinds the worktree to the
  `default` stream on the attached branch.
- **Storage.** `.sd/streams.json` stores the current stream and its bindings.
  The refs are the source of truth for commits; `streams.json` caches each tip.
  Atomic writes may leave `streams.json.tmp.<pid>.<timestamp>` or equivalent
  registered temporary files; `sd doctor` detects them as `registered-temp-residue`
  findings, plain `sd doctor` reports them without mutation, and `sd doctor fix`
  removes only registry-owned residue with `fixStatus: "removed"` or
  `fixStatus: "failed"`. These residue files are excluded from undo snapshots.

> **Why detached HEAD is fine here.** Detached HEAD normally scares git/VS Code
> users. soda tracks the named stream ref, so the detached worktree remains a
> valid stream context rather than an unreferenced Git checkout.

---

## Lifecycle walkthrough ✅

```bash
# You're on the reserved default stream, attached to your base branch.
sd stream                 # lists streams; "* default" is current

sd stream create feature-x       # create + switch:
                          #   refs/sd/streams/feature-x = <current commit>
                          #   HEAD detached at that commit
                          #   (the base branch is untouched)

# edit files, group them into changelists, then:
sd submit -d "first step" # advances refs/sd/streams/feature-x to a new commit;
                          # HEAD follows; the base branch remains untouched

sd submit -d "second step"  # the stream now has a 2-commit stack

sd stream switch default         # re-attach HEAD to the default stream's backing branch;
                          # your feature-x stack waits

sd stream switch feature-x       # come back; HEAD detaches at the feature-x tip again
```

What you **never** typed: `git branch`, `git checkout -b`, `git switch`. No
branch nouns.

---

## The switch guard ✅

Switching to a stream whose tip differs from your current commit performs a
worktree-moving checkout. If you have **opened files** (pending changes), that
would strand your work and desync soda's recorded have-revisions, so soda
**refuses** and tells you to submit or revert first.

Starting a **new** stream is always allowed even with opened files — a new
stream forks at your current commit, so the worktree never moves. That's the
common "branch off my current work" case, and it stays frictionless.

---

## The `post-checkout` boundary ✅

When a stream switch actually moves the worktree, soda runs the repo's own
`post-checkout` hook exactly once, right after the switch settles.

- It runs only when HEAD actually moved. Starting a new stream forks at the
  current commit, so nothing runs and `data.hooks` is `[]`.
- It runs once per `sd stream create <name>`, `sd stream switch <name>`, or
  `sd stream delete <name>` that must leave the current named stream. It does
  not run once per internal Git call. soda routes its own Git through an empty
  `core.hooksPath`, so the hook fires at the verb boundary rather than from
  inside soda's plumbing.
- It receives Git's own argument contract, `<previous-HEAD> <new-HEAD> 1`. The
  trailing `1` marks a branch checkout rather than a file checkout, which is the
  argument a husky-style hook inspects to decide whether to act.
- Its stdout and stderr are captured into the JSON envelope as `data.hooks[]`,
  never printed, so `sd stream` still emits exactly one JSON document.
- A non-zero exit is a warning, not a failure. The switch already happened, so
  the command still exits 0 and reports the hook's exit code.

Skip it for a single command with `-k`.

```bash
sd stream switch feature-x -k   # switch without running post-checkout
sd stream delete feature-x -k   # return to default and delete without running post-checkout
```

---

## Where `sd history` (the smartlog) fits ✅

`sd history` is the **smartlog** (the Sapling model): the lens onto your streams.
`sd journal` is the lower-level raw event-feed view.

The **smartlog is the lens onto streams.** Where `sd stream` lists names, the
smartlog shows the *shape* of your work:

- every **stream** and which one is **current** (`@`),
- each stream's **unpushed stack** — the commits it has ahead of its base
  (the upstream for `default`; the fork point / merge-base for a named stream),

In short: **`sd stream` answers "what lines of work exist?"; `sd history` (smartlog)
answers "what does my work look like right now?"** — without you ever building a
mental model from `git log` + `git branch`. `sd journal` remains for the raw
event timeline.

The JSON stream is a flat `kind`-tagged list: a `kind:"stream"` record per
stream (name, current, ahead) followed by a `kind:"commit"` record per commit in
that stream's unpushed stack (newest first, with sha and subject).

---

## Streams and changelists are orthogonal

A common point of confusion: streams do **not** replace changelists. They sit at
different layers.

- You are always **on exactly one stream** (per worktree). `default` unless you
  switched.
- Within that stream you have your usual **changelists** — uncommitted groupings
  of working-tree changes, splittable to the chunk. `sd opened`, `sd chunk`,
  `sd submit -c <cl>` all work as before; submit just lands the commit on the
  current stream's ref instead of always on `main`.

So the chunk/CL workflow from [`DIFF.md`](./DIFF.md) is unchanged; streams only
change **where submitted commits go** and **how you move between lines of work.**

---

## Publishing a stream: bind → push / pull ✅

A named stream is local-only until you publish it. Publishing **binds** the
stream to a remote branch and remembers that binding, so later push/pull are
seamless and **dynamic** — you can change the target by re-issuing the command.
A bound stream now also records provider-neutral PR anchors (`sourceRef`, `targetRef`, and the last seen remote review tip), so a sidequest can inherit the review stream without duplicating remote metadata.

soda never invents a branch name. The remote branch is **whatever you type**,
and it is independent of the local stream name.

### The binding

Stored per stream in `.sd/streams.json` (workspace, git-excluded):

| Field | Meaning |
| --- | --- |
| `remote` | the git remote, default `origin` |
| `remoteBranch` | the branch name on the remote (user-chosen, never auto-generated) |
| `targetRef` | the recorded PR target branch used for target pulls |
| `targetProvenance` | `explicit` when supplied with `-t`; `repo-default` when resolved from the repository default |
| `lastPushedTip` | the stream tip soda last published — the compare-and-swap / lease anchor |

A stream with no `remoteBranch` is **unbound**.

### Local vs remote: two noun-spaces

soda never overloads one name to mean both a local line and a remote branch,
because different verbs own different name-spaces:

- A **stream** is a *local* line of work (`refs/sd/streams/*`). It is named only
  by `sd stream create <name>` / `sd stream switch <name>` and shown in `sd history`. It never refers to anything remote.
- A **remote branch** is `origin/*`. On a named stream it is named as the
  argument to `sd push <branch>` / `sd pull <branch>`. On `default` it is named
  only by `sd stream bind <remote>/<branch>`.
- The **binding** is the bridge between the two: stream `feature` ⇄
  `origin/teammate-work`. The names may differ; the binding remembers the link.

So `sd stream create foo` / `sd stream switch foo` is the local stream foo; `sd pull foo` is the remote branch
foo on a named stream; the current stream is the implicit context for push/pull.

### Commands (dynamic + symmetric)

| Command | Behavior |
| --- | --- |
| `sd push <branch> [-t <target>]` | publish the current stream to `<branch>` — create it if new, fast-forward if your tip is ahead, else **refuse** and point you to `sd pull <branch>` (push never reconciles). Records `<branch>` as the binding and records explicit or repository-default target provenance. A *different* branch later **retargets**. |
| `sd push` | publish to the already-bound branch. Binding **unchanged**. Refuses (with guidance) if the stream is unbound. |
| `sd push -n` | inspect the live destination and return `pushEndpointId`. Return `remoteTip` only if the branch exists. |
| `sd files -s -p <paths...>` | compare selected files with the live push endpoint and return owners, HEAD, binding, tip, divergence, and endpoint identity without updating tracking refs. |
| `sd push -E <id>` | require the destination from live preview or outgoing history. |
| `sd push -e <oid\|none>` | verify a caller-supplied expected remote tip; normal publication requires fast-forward ancestry and fails closed on drift. |
| `sd push -b <remote>/<branch>` | verify the stream binding before fetch/push. |
| `sd push -f` | publish a deliberate history rewrite with a fresh remote-tip lease. Refuse if the remote changes during publication. |
| `sd pull <branch>` | on a named stream: integrate `<branch>` into the **current** stream, and bind/retarget to it. On `default`: refuse and point at `sd stream bind`. |
| `sd pull` | integrate the already-bound branch into the current stream. |
| `sd pull -f` | back up local commits and edits, then replace the current stream with the exact bound remote tip. |
| `sd stream bind <remote>/<branch>` | persist the current stream soda bind. First slash splits remote from branch. Does not write Git `@{u}`. |
| `sd stream unbind` | on `default`, restore `remoteBranch` from git `init.defaultBranch` and keep `remote`, HEAD, and files unchanged. Named streams clear `remoteBranch`. |

On the `default` stream, bind is the only writer. Recovery from a wrong remote
name is bind, then bare pull, then bare push:

```bash
sd stream bind origin/main
sd pull
sd push
```

A missing remote branch is allowed at bind time so the first `sd push` can
create it. Stale-remote refusal stays on the existing fast-forward push path.

### Publish to the inspected destination

For a new branch, `sd history -u` shows all local history. Use
`sd history -u -x` to exclude commits reachable from any branch advertised
by the push destination. This downloads missing branch history without
updating tracking refs. It does not use tags. `base` remains null. The
command fails if the destination branch exists or you use `-l` or `-r`.

If you do not know whether the branch exists, run `sd history -u -t -b origin/main`.
Soda reads the advertised branches once and downloads missing history for all
of them. If `destinationExists` is true, only the destination tip limits the
range (`base..head`). Otherwise Soda uses the same range as `-u -x`.
Do not combine `-t` with `-x`, `-l`, or `-r`.

Use `sd history -u -B -t` to require a stored stream binding or branch
tracking. `-B` also works with live `-u` or `-u -x`, not `-l` or `-r`.
An unbound read stops before network access (`detail.code: unbound`).
A failed remote read (`inspectionFailed`) does not prove branch absence.

For recovery, use `sd files -s -p -B -H -T paths.txt`. This returns `files`
and full-history `commits` for the same paths from one observation of the
push destination. Either name of a rename matches. A new branch excludes
ancestry on sibling branches. Soda does not update tracking refs. Omit `-H`
for file comparisons only. If a deletion is absent locally, check `remoteExists`
before you clear it. A remote commit can restore the file.

Check the destination and outgoing commits in `data`. Use `head`, `base`,
and `pushEndpointId` from that same result:

```text
sd push -b origin/main -s <head> -e <base> -E <pushEndpointId>
```

Use `-e none` if `base` is null. To submit pending edits instead, pass these
guards to `sd submit -p`. A null or missing ID cannot guard the address.
Inspect live without `-l` or `-r`. If there is still no ID, stop rather than
dropping `-E`. On a mismatch, review the new destination before you retry.

To publish only the edits you reviewed in the default changelist:

```text
sd submit -p -n -T paths.txt
sd submit -p -A <approvalToken> -T paths.txt -d "Publish reviewed edits"
```

Review `data.files`, `tree`, and the destination before you use `data.approvalToken`.
List both names of each move with exact case. Use `-0` on both commands for
NUL-separated paths. Soda skips `unchanged`, `ignored`, and `alreadyAbsent`
paths. `alreadyAbsent` means no owner and no file in HEAD or the worktree.
Check `worktreeExists` and, for regular no-op files, `worktreeSha256`. A `refused`
path, including a partial move or a file with a named owner, prevents approval
of the entire list. If nothing is included, the token is also null.

`worktreeSha256` covers the input bytes. `sha256` covers the bytes after
Git clean filters, encoding and line-ending conversion. Even a CRLF-to-LF
edit that leaves the stored bytes unchanged requires a new review. The token
also covers deletions, ownership, HEAD, the destination binding, endpoint ID
and remote tip. A mismatch stops the submit before the local commit.
If the push fails after commit, check `detail.submit` and retry only the push.

Both commands require a stored stream binding or configured branch tracking.
Use `sd files -s -p -B -T paths.txt` for the same rule without preparing a
commit. An `origin` remote alone is not a binding.

For a bound branch with no local commit (`headState: unborn`, `head: null`)
and no destination branch (`destinationExists: false`), use both guards:

```text
sd submit -p -n -s none -e none -T paths.txt
sd submit -p -A <approvalToken> -s none -e none -T paths.txt -d "First commit"
```

If either branch appears before approval, review again. The first commit has
`parents: []` and only the approved `committedPaths`. For a local commit that
already exists and a new remote branch, use `-s <oid> -e none` instead.

For strict HTTP(S) publication, set `noRedirects = true` in the `[soda]`
section of Git configuration before inspection. This rejects all redirects,
including port and path changes on the same host, for publication reads and
writes. The endpoint ID binds this setting. Inspect again if you change it.
Strict mode uses direct smart HTTP with rustls and public trust roots. It
does not use native credential callbacks or retry through the default client.
Use the final URL. This checks the request destination, not repository identity.
The default transport and pull/clone behavior do not change.

For a named changelist or a check that does not guard file contents:

```text
sd files -s -p -T paths.txt -b origin/main
sd submit -p -T paths.txt -d "Publish selected edits" -s <head> -b <remote>/<remoteBranch> -e <remoteTip> -E <pushEndpointId>
```

`-b` takes `<branch>` or `<remote>/<branch>`. A plain branch uses the remote that
the stream is bound to. If the text before the first `/` is a configured remote,
`-b` reads it as the remote. Otherwise the whole value is the branch name. A plain
branch on an unbound stream is an error.

Review `files[].owners` before the submit. These are file memberships, not a
lock on the edits. Check `sd chunks` for shared files. Pass the same path list
and use `-c <cl>` for a named changelist. Use `-e none` for a null `remoteTip`.
If `pushEndpointId` is null, stop. Add `-0` to both calls for a NUL-delimited list.

After a post-commit push failure, `sd files -s -p <paths...>` can check the selected
paths and branch divergence against the live publication destination in one
read. Its `-p` mode is distinct from fetch-oriented `-u`.

For a local path or `file://` destination, `sd push` and `sd submit -p`
with `-s`, `-e`, `-b`, `-E`, or `-A`, and `sd push -f`, require Git on `PATH`.
Soda uses Git's receive process with the selected commit and inspected tip.
If a receive hook rejects the update or Git cannot run, Soda reports failure.
It does not retry through the unguarded local transport. That transport
uses libgit2 and does not run Git receive hooks. If `detail.submit` contains
a commit, inspect the destination and retry only the push.

### Adopting an existing remote branch, and merging lines of work

`sd pull <branch>` is **adopt-or-integrate**, the symmetric twin of
`sd push <branch>`:

- **Adopt** an existing remote branch to work on it (git's `checkout`/`switch` of
  a remote branch): `sd pull <branch>` brings it into the current stream and binds
  it. To start a *fresh independent* line from a branch, first make the line
  explicit with `sd stream create <name>`, then `sd pull <branch>` to populate and bind
  it. A new line is always a deliberate `sd stream` act, never a side effect.
- **Merge** two lines of work: `sd merge <stream>` merges one local stream into
  the current one directly (no branch round-trip) — it records a union merge and
  `sd submit` finalizes a 2-parent commit. Merging through a branch also still
  works: publish stream B to its branch `b`, switch to stream A, then `sd pull b`
  to integrate B's commits into A through the union engine.
  Use `sd merge default` to merge the local default branch.

`sd pull <branch>` refuses if the current worktree has opened files (the same
guard as a stream switch): submit or revert first, so an integrate never strands
uncommitted work.

### First publish

Push sends the stream tip (`refs/sd/streams/<name>` = the detached HEAD).
**Push never reconciles** — it only creates a branch or fast-forwards. Adopting
or integrating an existing branch's history is `sd pull`'s job, never a silent
side effect of push.

- **New target** (the branch does not exist on the remote): create it by pushing
  the stream tip to `refs/heads/<branch>`, then record `lastPushedTip`.
- **Existing target, your tip descends it**: fast-forward push, then record
  `lastPushedTip`.
- **Existing target, diverged** (it already has work you don't have): **refuse**
  with `run 'sd pull <branch>' to adopt/integrate it first, then push`. soda never
  silently merges remote work into your stream on a push, and never prompts.

### `sd pull` on the default stream

If only one side has new commits, `sd pull` fast-forwards or reports `ahead`. If
both sides have new commits, the default is to replay the local commits on the
remote tip:

```text
before              sd pull / sd sync   -M merge
o---r1  origin      o---r1---a'---b'    o---r1-------m
 \                                       \         /
  a---b  main                             a---b----
```

Repeated pulls thus add no merge commits. Each new commit keeps its message,
author, committer, and dates. Use `sd pull -M merge` or `sd sync -M merge` for one
merge, or `sd config set pull.integrationMode merge` to make merge the default for
both commands.

The new commits are complete before the branch, the index, or the worktree
changes. If the replay cannot be exact, the pull changes nothing, exits with 1,
and gives the reason in `detail.code`. It never changes to a merge on its own.

| `detail.code` | Reason |
| --- | --- |
| `published-commit` | A remote branch or a recorded push has a local commit. |
| `merge-commit` | The local commits include a merge, which can hold a manual resolution. |
| `empty-commit`, `unsupported-commit` | A commit has no change, or has a signature that a new commit cannot keep. |
| `conflict` | A commit conflicts with the remote changes. `step`, `commit`, and `paths` identify it. |
| `already-applied` | The remote already has the change of a local commit. |
| `dependent-stream` | A stream or sidequest started from a local commit. |
| `open-files`, `ignored-files` | The new tip would replace open or ignored files. |
| `operation-in-progress`, `unrelated-histories`, `commit-policy` | Another operation is not finished, there is no common commit, or `commit.blocked` is on. |

If the local commits already include a merge from an earlier pull, use
`-M merge` until those commits are pushed.

`sd pull -n` fetches, then lists the commits in `replay` and gives the reason in
`blocked`. A `rebased` result has `rewrittenCommits` (the old and new ID of each
commit) and `recoveryRef`. That reference holds the previous tip until the next
rebase pull, and `sd describe <recoveryRef>` shows it. A pull is not an undo step,
so `sd undo` cannot reverse it.

### `sd pull` on a bound stream

Once bound, the stream's upstream **is** its remote branch. `sd pull` reconciles
the stream tip against `origin/<remoteBranch>`, so a tag or someone else's commit
made on the remote branch flows back into the stream. While bound, the stream
**stops rebasing onto the default base**; freshening with `main` happens through
the remote branch or an explicit retarget.

`sd pull` fast-forwards when the remote advanced and the stream did not. A true
divergence (both the stream and the branch moved) records a union merge as a
pending transaction. Resolve any conflicts, then submit to finalize the
two-parent merge. `sd pull <branch>` integrates an existing branch into the
current named stream. Explicit `sd pull -f` backs up local commits and edits,
then replaces the current stream with the exact bound remote tip. It accepts
no branch override.

`sd sync` is `sd pull` and then `sd push`. On the default stream it takes the same
`-M <rebase|merge>`, reads the same `pull.integrationMode`, and refuses for the
same reasons:

- **Rebase (default).** The result has `pullStatus: "rebased"`, `rewrittenCommits`,
  and `recoveryRef`, and the new commits are published. If the rebase cannot
  continue, sync changes nothing and publishes nothing.
- **Merge.** A clean merge is committed and published in one step. A merge with
  conflicts stays open and publishes nothing. Resolve the conflicts and run
  `sd continue`, which completes the merge but does not publish it. Its result has
  `published: false` and the next command in `next`. Check the result, then run
  `sd push`. `sd submit -p` completes the merge and publishes it in one step.

If another writer publishes first, the remote keeps the other commit and sync
reports that the pull is complete but the push failed. Run `sd sync` again.
`sd pull` never publishes.

### `sd push` on a bound stream

The normal update policy is **auto**:

- stream tip **descends** `origin/<remoteBranch>` → plain fast-forward push.
- `origin/<remoteBranch>` **descends** the tip → already published / behind: run
  `sd pull`.
- a local `sd pull` rebase **rewrote** already-pushed commits → push
  `--force-with-lease` pinned to `lastPushedTip`. The lease refuses if the remote
  moved past `lastPushedTip` (the tagging case), so you never clobber remote work;
  the fix is to `sd pull` first, then push. This is the seamless loop.

Explicit `sd push -f` permits a deliberate history rewrite with a freshly
fetched remote-tip lease. Publication stops if that remote tip changes during
the operation, including concurrent creation of a new branch.

### The binding picture

```mermaid
flowchart LR
  subgraph local["Local repo (streams)"]
    D["default stream<br/>= refs/heads/main"]
    F["stream feature-x<br/>refs/sd/streams/feature-x"]
    S["stream spike<br/>refs/sd/streams/spike"]
  end
  subgraph origin["origin (remote branches)"]
    M["main"]
    T["teammate-work"]
  end
  D -->|"always tracks"| M
  F -->|"binding: remoteBranch=teammate-work<br/>lastPushedTip"| T
  S -.->|"unbound: no remoteBranch yet"| origin
```

The `default` stream is permanently the reserved base stream. A named stream is
unbound until its first `sd push <branch>` / `sd pull <branch>`; the binding then
links it to one remote branch (names may differ).

### Worked examples

**Publish a new line of work, then iterate.**

```bash
sd stream create feature-x            # new local stream, detached at the fork point
# ...edit, group into CLs...
sd submit -d "first step"      # commit lands on refs/sd/streams/feature-x

sd push feature-x             # first publish: creates origin/feature-x,
                              # records remoteBranch=feature-x + lastPushedTip
# ...more work...
sd submit -d "second step"
sd push                       # bare push: fast-forwards origin/feature-x
```

**Someone tags or commits on the remote branch; bring it back, keep going.**

```bash
# A teammate (or CI) pushed a commit onto origin/feature-x.
sd push                       # rejected: behind. Run sd pull first.
sd pull                       # integrates origin/feature-x into the stream
sd submit -d "third step"
sd push                       # now a clean fast-forward again
```

**A local rebase rewrote already-pushed commits.**

```bash
sd pull                       # rebasing the stream rewrote its commit SHAs
sd push                       # auto: not a ff, so --force-with-lease pinned to
                              # lastPushedTip. Succeeds iff origin/feature-x is
                              # still the tip we last pushed (no one else moved it).
```

**Adopt an existing remote branch to work on it.**

```bash
sd stream create review-fix          # make the local line explicit first
sd pull teammate-work         # adopt: integrate origin/teammate-work into this
                              # stream and bind to it
# ...iterate...
sd push                       # updates origin/teammate-work
```

**Retarget to a different branch.**

```bash
sd push release-candidate     # different branch name -> retargets the binding
                              # to release-candidate and publishes there
```

**Merge two local lines of work through a branch** (`sd merge <stream>` also does
this directly, without the remote round-trip).

```mermaid
sequenceDiagram
  participant B as stream B
  participant rb as origin/b
  participant A as stream A (current)
  B->>rb: sd push b
  Note over A: sd stream create A
  rb->>A: sd pull b
  Note over A: B's commits now integrated into A
```

```bash
sd stream create B && sd push b       # publish B to origin/b
sd stream switch A                    # switch to the target line
sd pull b                      # integrate B's commits into A via the union engine
```

### The push decision

```mermaid
flowchart TD
  P["sd push (bound stream)"] --> Q{"stream tip vs origin/&lt;branch&gt;"}
  Q -->|"tip descends remote"| FF["fast-forward push"]
  Q -->|"remote descends tip"| BH["behind -> run sd pull"]
  Q -->|"diverged (local rebase rewrote pushed commits)"| L{"origin still at lastPushedTip?"}
  L -->|"yes"| FWL["push --force-with-lease (safe rewrite)"]
  L -->|"no: remote moved (e.g. a tag)"| PF["lease fails -> run sd pull first"]
```

### PR-backed sidequest loop ✅

A bound stream is the remote-facing review identity. A published sidequest is the disposable worktree over that bound stream:

```bash
sd stream create review
sd pull teammate-work
sd sidequest start pr-review -e review
cd "$(sd sidequest path pr-review | jq -r .data[0].path)"
# ...edit, sd submit...
sd sync                                     # bound-source pull + bound-review push
sd pull main                                # separate explicit recorded-target pull
sd conflicts -l
sd resolve <path> -r mine
sd continue
sd push                                     # argumentless push to the bound review branch
sd sidequest status pr-review
sd sidequest close pr-review
```

Key rules:

- `sd sidequest start -e <stream>` reuses the already-bound stream; it does not create a child review stream.
- Stream switching remains guarded inside an active sidequest.
- A bound named stream uses ordinary `sd sync` from the main worktree or a PR-backed sidequest; it pulls only the stored source branch and then pushes that binding. It does not select a PR target.
- An explicit `sd pull <target>` is separate and is allowed only for the exact recorded PR target from the bound remote; other pull branches or remotes are rejected before fetch. The target pull preserves the review binding.
- `sd push <branch> -t <target>` publishes with explicit target metadata. Supplying `-t` records explicit target provenance; omitting it uses the repository default target and records repo-default provenance. Argumentless `sd push` publishes the stored binding.
- A successful push transitions an active sidequest to `published`; `sd sidequest finish` refuses a published sidequest. The terminal choices are `sd sidequest close <name>` after review or `sd sidequest abandon <name>` to discard it.
- `target-contained` is an allowed fast-forward outcome of an explicit recorded-target pull; its following argumentless `sd push` may empty the review. If a bound `sd sync` conflicts, resolve it and run `sd continue`; that finalizes the merge but does not publish it. Check the result, then run `sd push`.
- `sd sidequest status` reports the local review tip, remote review tip, drift, and the bound PR anchors.
- `sd sidequest close` retires the published sidequest after the review is complete.

## Status summary

| Capability | Status |
| --- | --- |
| `sd stream` — list / create / switch | ✅ |
| Named stream = `refs/sd/streams/<name>` + detached HEAD | ✅ |
| `default` stream = the real git branch; switch re-attaches | ✅ |
| `sd submit` advances the stream ref (base branch untouched) | ✅ |
| Opened-files guard on worktree-moving switches | ✅ |
| `sd history` smartlog — streams + each stream's unpushed commit stack | ✅ |
| `sd status` shows the current stream instead of raw detached HEAD | ✅ |
| `sd stream delete <name>` (delete a stream) | ✅ |
| `sd pull` on a stream rebases onto the advanced default (fetch + ff first) | ✅ |
| First-class conflicts: `sd pull` reports conflicted paths, never hard-aborts | ✅ |
| Pull carries uncommitted CLs across the rebase; overlaps become worktree conflict markers | ✅ |
| Conflicts stored structurally (versioned `conflicts.json`), lossless for every conflict shape | ✅ |
| Repeated pulls re-merge from the stored sides — single-level, no nested markers (jj model) | ✅ |
| `sd conflicts` lists carried conflicts; `sd resolve <file>` clears one after reconciling | ✅ |
| Named-CL chunk ownership survives the carry (re-binds by content signature) | ✅ |
| Stream→branch binding stored in `streams.json` (remote/remoteBranch/lastPushedTip) | ✅ |
| `sd stream bind` / `sd stream unbind` write the soda bind; they do not write Git `@{u}` | ✅ |
| `sd status` shows attached branch, soda bind, and Git `@{u}` as three identities | ✅ |
| `sd doctor` keeps a valid soda bind that differs from the attached branch | ✅ |
| `sd push <branch>` binds + publishes a named stream (creates the remote branch) | ✅ |
| `sd push` updates the bound branch (auto ff / `--force-with-lease`, refuses on remote-advance) | ✅ |
| `sd pull` and `sd sync` on `default` replay unpublished local commits on the remote tip; `-M merge` or `pull.integrationMode` selects a merge | ✅ |
| `sd pull <branch>` on a named stream adopts/integrates a remote branch; on `default` it refuses | ✅ |
| `sd pull` stream/branch true-divergence union-merge (records a pending merge, finalize builds the 2-parent commit) | ✅ |
| Bindings shown in `sd stream`, `sd status`, and the `sd history` smartlog | ✅ |
| Local stream-to-stream merge (`sd merge <stream>`) — avoids the remote round-trip | ✅ |

---

## Git interop

The working tree remains a valid git repo. `default` is a stream with a backing
branch binding, and named streams are git refs plus a detached HEAD.
