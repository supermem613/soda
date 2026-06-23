# Streams: branchless lines of work

This document explains **streams** — soda's answer to "branches suck" — in
detail, and how the planned **`sd log` smartlog** fits. It is the companion to
[`SCENARIOS.md`](./SCENARIOS.md) Scenario 3 (branchless daily loop) and
Scenario 4 (stream → PR).

Status is marked inline: ✅ shipped today · 🎯 planned (designed, not built).

---

## The one-paragraph mental model

A **stream** is a hidden, named line of work — a chain of commits you build up
without ever naming, creating, or switching a git *branch*. You start a stream,
make changelists, submit them (they land *on the stream*, not on `main`), and
move between streams freely. Branches only reappear when you publish (push → PR,
Scenario 4) or explicitly ask for one. This is the jj/Sapling model: the line of
work is first-class; the branch is publish-time metadata.

---

## Why streams exist

In git, the **branch is the workspace**. To keep two independent lines of work
you must create and switch branches; a wrong checkout strands your edits; and
every parallel effort forces branch ceremony into the daily loop. soda's goal
(Scenario 3) is that **a normal day names zero branches.** Streams deliver that:
you see streams and changelists; branches stay out of sight.

---

## Three layers: stream vs changelist vs branch

soda has three distinct concepts. Keeping them straight is the whole game:

| Layer | What it is | Committed? | Visible in `git branch`? |
| --- | --- | --- | --- |
| **Branch** | A normal git branch (`refs/heads/*`) | yes | yes |
| **Stream** | A hidden line of commits (`refs/sd/streams/*`) | yes | **no** |
| **Changelist (CL)** | An *uncommitted* grouping of working-tree changes | **no** | n/a |

- A **changelist** lives *inside whatever stream you're currently on*. It's the
  uncommitted unit (down to chunk granularity — see [`DIFF.md`](./DIFF.md)).
  `sd submit` turns a CL into a commit **on the current stream**.
- A **stream** is the chain of those commits. It is anchored by a git ref under
  `refs/sd/streams/`, which is **not** a branch, so it never shows up in
  `git branch`, VS Code's branch picker, or `sd switch`.
- A **branch** is ordinary git. The special `default` stream *is* your real
  branch; named streams are not branches at all.

So: **CLs are what you're editing now; the stream is where your commits go;
branches are for publishing.**

---

## How streams map to git (the honest mechanics) ✅

soda is a thin layer over git, so a stream is a real git construct — just not a
branch.

- **A named stream is `refs/sd/streams/<name>` with a detached HEAD.** When you
  switch to `feature-x`, soda points `refs/sd/streams/feature-x` at the current
  commit (the fork point) and checks it out with a **detached HEAD**. Because the
  ref lives under `refs/sd/` and not `refs/heads/`, git never lists it as a
  branch. That invisibility *is* the branch-hiding mechanism.
- **The `default` stream is your real git branch.** Switching to `default`
  re-attaches HEAD to the branch you started on (recorded as `defaultBranch` in
  `.sd/streams.json`). On `default`, soda behaves exactly like plain git — no
  detached HEAD, full git-native compatibility.
- **`sd submit` advances the stream's ref.** On a named stream it CAS-advances
  `refs/sd/streams/<name>` and moves the detached HEAD to the new commit; the
  base branch (`main`) is **untouched**. On `default` it advances the branch as
  it always has.
- **Storage.** The registry, the per-worktree current pointer, and the recorded
  base branch live in `.sd/streams.json` (workspace; git-excluded). The refs are
  the source of truth for commits; `streams.json` caches each tip.

> **Why detached HEAD is fine here.** Detached HEAD normally scares git/VS Code
> users. soda's planned VS Code extension renders streams and ignores git's
> branch view, so the detachment is hidden. That decision is what lets soda use
> the truest jj-style model (anonymous lines + `refs/sd/*`) instead of a weaker
> "hidden real branch" hack.

---

## Lifecycle walkthrough ✅

```bash
# You're on main (the default stream). Plain git, HEAD attached.
sd stream                 # lists streams; "* default" is current

sd stream feature-x       # create + switch:
                          #   refs/sd/streams/feature-x = <current commit>
                          #   HEAD detached at that commit
                          #   (main is untouched)

# edit files, group them into changelists, then:
sd submit -d "first step" # advances refs/sd/streams/feature-x to a new commit;
                          # HEAD follows; main still untouched

sd submit -d "second step"  # the stream now has a 2-commit stack

sd stream default         # re-attach HEAD to main; your feature-x stack waits

sd stream feature-x       # come back; HEAD detaches at the feature-x tip again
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

## Where `sd log` (the smartlog) fits ✅

`sd log` is no longer an alias for `sd changes`. It is now the **smartlog** (the
Sapling model): the lens onto your streams. `sd changes` keeps the linear list
of submitted changelists.

The **smartlog is the lens onto streams.** Where `sd stream` lists names, the
smartlog shows the *shape* of your work:

- every **stream** and which one is **current** (`@`),
- each stream's **unpushed stack** — the commits it has ahead of its base
  (the upstream for `default`; the fork point / merge-base for a named stream),
- planned: the base branch collapsed to a single line, and PR status per stream
  once Scenario 4 (stream → PR) lands.

In short: **`sd stream` answers "what lines of work exist?"; `sd log` (smartlog)
answers "what does my work look like right now?"** — without you ever building a
mental model from `git log` + `git branch`. `sd changes` remains for the plain
linear history.

The JSON stream is a flat `kind`-tagged list: a `kind:"stream"` record per
stream (name, current, ahead) followed by a `kind:"commit"` record per commit in
that stream's unpushed stack (newest first, with sha and subject). Richer
multi-stream graph art and PR status are planned.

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

## Publishing a stream: bind → push / pull (Phase C) 🎯

A named stream is local-only until you publish it. Publishing **binds** the
stream to a remote branch and remembers that binding, so later push/pull are
seamless and **dynamic** — you can change the target by re-issuing the command.

soda never invents a branch name. The remote branch is **whatever you type**,
and it is independent of the local stream name.

### The binding

Stored per stream in `.sd/streams.json` (schema v2; workspace, git-excluded):

| Field | Meaning |
| --- | --- |
| `remote` | the git remote, default `origin` |
| `remoteBranch` | the branch name on the remote (user-chosen, never auto-generated) |
| `lastPushedTip` | the stream tip soda last published — the compare-and-swap / lease anchor |

A stream with no `remoteBranch` is **unbound**.

### Local vs remote: two noun-spaces

soda never overloads one name to mean both a local line and a remote branch,
because different verbs own different name-spaces:

- A **stream** is a *local* line of work (`refs/sd/streams/*`). It is named only
  by `sd stream <name>` and shown in `sd log`. It never refers to anything remote.
- A **remote branch** is `origin/*`. It is named *only* as the argument to
  `sd push <branch>` / `sd pull <branch>`, where the argument is **always** a
  remote branch.
- The **binding** is the bridge between the two: stream `feature` ⇄
  `origin/teammate-work`. The names may differ; the binding remembers the link.

So `sd stream foo` is the local stream foo; `sd pull foo` is the remote branch
foo; the current stream is the implicit context for push/pull.

### Commands (dynamic + symmetric)

| Command | Behavior |
| --- | --- |
| `sd push <branch>` | publish the current stream to `<branch>` — create it if new, fast-forward if your tip is ahead, else **refuse** and point you to `sd pull <branch>` (push never reconciles). Records `<branch>` as the binding. A *different* branch later **retargets**. |
| `sd push` | publish to the already-bound branch. Binding **unchanged**. Refuses (with guidance) if the stream is unbound. |
| `sd pull <branch>` | integrate `<branch>` into the **current** stream, and bind/retarget to it. |
| `sd pull` | integrate the already-bound branch into the current stream. |

On the `default` stream (an attached branch), `sd push`/`sd pull` are unchanged:
they operate on the real branch through the same reconcile engine.

### Adopting an existing remote branch, and merging lines of work

`sd pull <branch>` is **adopt-or-integrate**, the symmetric twin of
`sd push <branch>`:

- **Adopt** an existing remote branch to work on it (git's `checkout`/`switch` of
  a remote branch): `sd pull <branch>` brings it into the current stream and binds
  it. To start a *fresh independent* line from a branch, first make the line
  explicit with `sd stream <name>`, then `sd pull <branch>` to populate and bind
  it. A new line is always a deliberate `sd stream` act, never a side effect.
- **Merge** two lines of work: a stream's commits travel through its branch.
  Publish stream B to its branch `b`, switch to stream A, then `sd pull b` to
  integrate B's commits into A through the union engine. The merge flows through
  the branch; there is no separate local merge primitive in the git-only model
  (a convenience `sd merge` may come later).

`sd pull <branch>` refuses if the current worktree has opened files (the same
guard as a stream switch): submit or revert first, so an integrate never strands
uncommitted work.

### F1 — first publish (establish the branch)

`ours` is the stream tip (`refs/sd/streams/<name>` = the detached HEAD).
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

### F2 — `sd pull` on a bound stream (integrate remote advances)

Once bound, the stream's upstream **is** its remote branch. `sd pull` reconciles
the stream tip against `origin/<remoteBranch>`, so a tag or someone else's commit
made on the remote branch flows back into the stream. While bound, the stream
**stops rebasing onto the default base** (the Phase-B behavior); freshening with
`main` happens through the remote branch or an explicit retarget.

Today `sd pull` integrates by **fast-forward only** (the common case: the remote
advanced, your stream did not). A true divergence (both the stream and the branch
moved) is **refused** with guidance until the stream working-tree union-merge
lands; `sd pull <branch>` likewise **adopts** an existing branch into the current
stream by fast-forward. `sd pull -f` discards conflicting local worktree changes.

### F3 — `sd push` on a bound stream (publish local iteration)

The update policy is **auto**:

- stream tip **descends** `origin/<remoteBranch>` → plain fast-forward push.
- `origin/<remoteBranch>` **descends** the tip → already published / behind: run
  `sd pull`.
- a local `sd pull` rebase **rewrote** already-pushed commits → push
  `--force-with-lease` pinned to `lastPushedTip`. The lease refuses if the remote
  moved past `lastPushedTip` (the tagging case), so you never clobber remote work;
  the fix is to `sd pull` first, then push. This is the seamless loop.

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

The `default` stream is permanently the real branch. A named stream is unbound
until its first `sd push <branch>` / `sd pull <branch>`; the binding then links it
to one remote branch (names may differ).

### Worked examples

**Publish a new line of work, then iterate.**

```bash
sd stream feature-x            # new local stream, detached at the fork point
# ...edit, group into CLs...
sd submit -d "first step"      # commit lands on refs/sd/streams/feature-x

sd push feature-x             # F1 first publish: creates origin/feature-x,
                              # records remoteBranch=feature-x + lastPushedTip
# ...more work...
sd submit -d "second step"
sd push                       # F3 bare push: fast-forwards origin/feature-x
```

**Someone tags or commits on the remote branch; bring it back, keep going.**

```bash
# A teammate (or CI) pushed a commit onto origin/feature-x.
sd push                       # rejected: behind. Run sd pull first.
sd pull                       # F2: integrates origin/feature-x into the stream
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
sd stream review-fix          # make the local line explicit first
sd pull teammate-work         # adopt: integrate origin/teammate-work into this
                              # stream and bind to it
# ...iterate...
sd push                       # updates origin/teammate-work
```

**Retarget to a different branch.**

```bash
sd push release-1.2           # different branch name -> retargets the binding
                              # to release-1.2 and publishes there
```

**Merge two local lines of work (through a branch, until `sd merge` lands).**

```mermaid
sequenceDiagram
  participant B as stream B
  participant rb as origin/b
  participant A as stream A (current)
  B->>rb: sd push b
  Note over A: sd stream A
  rb->>A: sd pull b
  Note over A: B's commits now integrated into A
```

```bash
sd stream B && sd push b       # publish B to origin/b
sd stream A                    # switch to the target line
sd pull b                      # integrate B's commits into A via the union engine
```

### The push decision (F3), exactly

```mermaid
flowchart TD
  P["sd push (bound stream)"] --> Q{"stream tip vs origin/&lt;branch&gt;"}
  Q -->|"tip descends remote"| FF["fast-forward push"]
  Q -->|"remote descends tip"| BH["behind -> run sd pull"]
  Q -->|"diverged (local rebase rewrote pushed commits)"| L{"origin still at lastPushedTip?"}
  L -->|"yes"| FWL["push --force-with-lease (safe rewrite)"]
  L -->|"no: remote moved (e.g. a tag)"| PF["lease fails -> run sd pull first"]
```

### What is deferred

Stacked streams → stacked PRs requires a stream-parent model and a PR layer.
In the git-only model there is no PR, so stacked streams collapse to independent
branch pushes; the parent/base wiring is deferred until a PR base needs it.

---

## Status summary

| Capability | Status |
| --- | --- |
| `sd stream` — list / create / switch | ✅ |
| Named stream = `refs/sd/streams/<name>` + detached HEAD | ✅ |
| `default` stream = the real git branch; switch re-attaches | ✅ |
| `sd submit` advances the stream ref (base branch untouched) | ✅ |
| Opened-files guard on worktree-moving switches | ✅ |
| `sd log` smartlog — streams + each stream's unpushed commit stack | ✅ |
| `sd status` shows the current stream instead of raw detached HEAD | ✅ |
| `sd stream -d <name>` (delete a stream) | ✅ |
| `sd pull` on a stream rebases onto the advanced default (fetch + ff first) | ✅ |
| First-class conflicts: `sd pull` reports conflicted paths, never hard-aborts | ✅ |
| Pull carries uncommitted CLs across the rebase; overlaps become worktree conflict markers | ✅ |
| Conflicts stored structurally (versioned `conflicts.json`), lossless for every conflict shape | ✅ |
| Repeated pulls re-merge from the stored sides — single-level, no nested markers (jj model) | ✅ |
| `sd conflicts` lists carried conflicts; `sd resolve <file>` clears one after reconciling | ✅ |
| Named-CL chunk ownership survives the carry (re-binds by content signature) | ✅ |
| Stream→branch binding stored in `streams.json` (remote/remoteBranch/lastPushedTip) | ✅ |
| `sd push <branch>` binds + publishes a stream (creates the remote branch) | ✅ |
| `sd push` updates the bound branch (auto ff / `--force-with-lease`, refuses on remote-advance) | ✅ |
| `sd pull <branch>` adopts/integrates a remote branch into the current stream (fast-forward); retargets | ✅ |
| `sd pull` stream/branch true-divergence union-merge (currently refuses) | 🎯 |
| Bindings shown in `sd stream`, `sd status`, and the `sd log` smartlog | ✅ |
| Local stream-to-stream merge (`sd merge`) — backlog, avoids the remote round-trip | 🎯 |

---

## How this serves the north star

Streams are the mechanism behind **Scenario 3 (branchless daily loop)** and the
foundation for **Scenario 4 (stream → PR)** in [`SCENARIOS.md`](./SCENARIOS.md).
The invariant that the working tree stays a valid git repo (Global Invariant 5)
holds: `default` is plain git, and named streams are real git refs plus a
detached HEAD — nothing git can't represent.
