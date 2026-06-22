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
  base branch live in `.sd/streams.json` (sidecar; git-excluded). The refs are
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
| Stream → PR, push iteration (Scenario 4 / Phase C) | 🎯 |

---

## How this serves the north star

Streams are the mechanism behind **Scenario 3 (branchless daily loop)** and the
foundation for **Scenario 4 (stream → PR)** in [`SCENARIOS.md`](./SCENARIOS.md).
The invariant that the working tree stays a valid git repo (Global Invariant 5)
holds: `default` is plain git, and named streams are real git refs plus a
detached HEAD — nothing git can't represent.
