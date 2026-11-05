# Core workflows

These are durable workflows supported by soda. Use them to understand the
command model and the guarantees users can rely on.

soda is **agent-first version control for ordinary git repos**. The throughline
of every scenario below is the same: *the human or agent works in soda's
primitives (changelists, chunks, streams) and never has to drop into git's
mental model to stay un-stuck.* git is the storage engine and the
interop boundary (commits, branches, PRs on the remote); it is not the surface.

---

## Global invariants (hold across every scenario)

These never bend. A change that violates one is a bug.

1. **Union equals the worktree.** The union of every changelist's content for a
   file reconstructs the working-tree bytes exactly — nothing dropped, nothing
   double-counted.
2. **Each changelist is a real git blob/commit.** What soda shows for a CL is
   exactly what `sd submit` / `sd pack` will materialize. No surprise at commit
   time.
3. **Reads never mutate.** `sd diff`, `sd chunks`, `sd opened`, `sd history`,
   `sd status` are side-effect free.
4. **soda never silently drops work.** Ambiguity fails loud or is represented
   (e.g. a conflicted chunk), never discarded.
5. **The working tree stays a valid git repo on disk.** Even when soda hides
   branches behind streams, the bytes git sees remain consistent so the remote
   (commits, branches, PRs) is plain git.
6. **JSON-only.** Every command emits a structured JSON envelope. There is no
   human or tagged output format; only `sd help` / `-h` is plain text.
7. **One creator of `.sd`.** The soda workspace (`.sd/`) is created by exactly one
   mechanism: the `initializeOrAdopt` primitive, reached only through an
   establishing verb (`sd init`, `sd clone`, `sd connect`) or `sd doctor fix`.
   Every other repo-scoped command fails loud with `run \`sd init\`` on an
   un-adopted repo and creates nothing. The sole exception is `sd status`, which
   returns a git-only degraded snapshot flagged `initialized: false` and still
   touches no `.sd`.

---

## Scenario 1 — Multi-changelist editing (chunk-level) ✅

Shared-file shelves preserve the other changelists: save A's regions, keep B and
default edits in place, then restore A into its target changelist. Restore
transports the saved regions to current HEAD and composes only disjoint regions.
Shared spans or edit anchors refuse before any file or conflict record is written.
`-f` does not bypass this guard. Interrupted work, metadata or pop steps retain the
shelf for the same-request retry. No raw checkout is needed.

**Story.** I edit one file and its changes belong to several logical units. I
want chunk A in changelist `fix-auth` and chunk B in `refactor`, from the *same*
dirty file, and submit, pack, or shelve each independently — without staging
ceremony or splitting the file by hand.

**Why it's hard.** git has one index. A file is staged or not; you cannot keep
two independent partial states of the same file in flight.

**soda's promise.** A file's changed lines are split into **chunks**; each chunk
is owned by exactly one changelist (`default` until assigned). One dirty file
can have regions in several CLs at once, including within one displayed hunk.
Ownership survives line shifts and unambiguous re-edits. New pristine-text and
boundary edits use `default`. Ambiguous edits retain their earlier claims and
block unsafe scoped writes instead of silently losing ownership.

**Walkthrough.**
```bash
# edit src/auth.ts (two unrelated changes)
sd chunks src/auth.ts                 # read chunk boundaries + ownership
sd chunk -c fix-auth src/auth.ts:10-14
sd chunk -c refactor src/auth.ts:40-52
sd submit -c fix-auth -d "tighten auth check"   # only its chunks land
```

**Contract.** Full read/write spec in [`DIFF.md`](./DIFF.md) (`sd diff` bundle,
`sd chunks`, `sd chunk`). This scenario is shipped and e2e-covered.

---

## Scenario 2 — Reconcile under pending work, no weirdness ✅

**Story.** I have pending changelists (possibly chunk-split across several CLs)
and the upstream moved. I run one command to catch up. It never refuses because
"you have uncommitted changes," never silently strands my edits, and represents
real conflicts instead of aborting.

**Why it's hard.** soda's changelists are *uncommitted*, so inbound history
moving under them is the fragile case in every VCS: git stash-dance, merge
aborts, "please commit or stash first."

**soda's promise (the jj insight, applied just-in-time).** Pending work is
treated as if it were a commit for the duration of a reconcile:
1. **Snapshot** each pending CL (with its chunk ownership) into an ephemeral
   commit.
2. **Rebase** the line of work onto the new upstream.
3. **Rematerialize** the CLs back into working-tree state + chunk ownership.

Reconcile therefore behaves like a rebase, not a stash-dance. **Conflicts are
first-class**: a conflicted chunk lands in the worktree with markers and is
flagged `conflicted` in soda's state, so `sd pull` **never hard-aborts** — it
produces a state you resolve in the CL. Append-only / disjoint-path divergence
still unions losslessly (already shipped).

**Walkthrough.**
```bash
sd pull                 # fetch, rebase my stream + pending CLs, re-lay chunks
# if a chunk conflicts:
sd status               # shows the conflicted chunk(s), nothing lost
# resolve in the worktree, then continue; the CL keeps its identity
```

**Status.** Shipped. Union/disjoint reconcile via `sd pull`/`sd sync`, the
snapshot→rebase→rematerialize carry of pending CLs, and first-class conflicts are
all shipped, as is the merge experience on top (`sd merge`, the
branch-divergence union merge, by-ref / by-chunk `sd resolve`, the vdiff
resolver, and a `tripleHash` rerere cache). **No design makes pending CLs a
reason that pull/merge fails.**

On `sd sync`, a **clean** (zero-conflict) divergence of a bound default stream
now **converges and publishes** in one step: the union merge lands, HEAD
advances, the result is pushed, and no opened files are left behind. Divergence
with conflicts, and `sd pull` in every case, still record a pending merge and
defer the finalize to `sd continue`.

---

## Scenario 3 — Stream-first daily loop ✅

**Story.** I never think about a no-stream state. I always work on a stream;
the reserved `default` stream is the base stream and the branch is only the
binding detail for that stream. I open work, edit, submit, and keep several
independent lines going — without naming, creating, or switching a branch. A
remote branch name appears when I bind with `sd stream bind` or, on a named
stream, when I publish.

**Why it's hard.** In git the branch *is* the workspace; parallel lines force
branch ceremony, and a wrong checkout strands work. soda's surface needs to be
stream-first so the daily loop never requires a no-stream state.

**soda's promise.** Lines of work are **streams**. Every worktree is always on
one stream; `default` is the reserved base stream, not a no-stream state, and
the branch is only the attached implementation detail for that stream.
Day-to-day you see streams and changelists, never branches. `sd history` is a
**smartlog**: your streams, your unpushed stack, and where you are — with the
thousands of upstream commits and all branch ceremony elided. Branches remain
publish-time or default-stream binding metadata, not the primary identity of the
workspace.

**Walkthrough.**
```bash
sd stream create feature-x        # start a hidden line of work (auto if omitted)
# edit, sd chunk, sd submit ... all within the stream, no branch named
sd history                 # smartlog: my streams + unpushed stack, branches hidden
sd stream                  # list my lines of work
```

**Status.** Shipped. `sd stream` (list / create / switch / delete),
`refs/sd/streams/*` anchoring, stream-aware `sd submit` and `sd status`, the
opened-files switch guard, and the `sd history` smartlog are all shipped. The
detailed model is in [`STREAMS.md`](./STREAMS.md). **A normal day requires zero
branch nouns.**

---

## Related scenarios (documented elsewhere)

- **Agent pack-per-step rewind** — snapshot every step as a portable `.dpk`,
  rewind/replay/ship without rewriting git history. See [`AGENTIC.md`](./AGENTIC.md).
- **Visual + offline diff (vdiff)** — render and operate on chunks live, or from
  a captured self-contained `sd diff` stream with no checkout/workspace. See
  [`DIFF.md`](./DIFF.md).

---

## Worked examples — how to drive each scenario with `sd`

One concrete flow per workflow.

### Scenario 1 — Multi-changelist editing ✅

You edited `src/auth.ts` and the changes belong to two logical units.

```bash
sd chunks src/auth.ts                  # ✅ read the file's change chunks + ownership
sd chunk -c fix-auth src/auth.ts:10-14 # ✅ assign one chunk to the fix-auth CL
sd chunk -c refactor src/auth.ts:40-52 # ✅ assign another to the refactor CL
sd diff -c fix-auth                    # ✅ review just that CL's chunks
sd submit -c fix-auth -d "tighten auth check"  # ✅ only its chunks land
```

### Scenario 2 — Reconcile under pending work ✅

You hold pending changelists and the upstream moved.

```bash
sd opened                 # ✅ your pending work, grouped by changelist
sd pull                   # ✅ on a stream: fetch + advance the default, rebase your
                          #    CLs onto it, and represent any overlap as a
                          #    first-class worktree conflict — pull never aborts
sd status                 # ✅ shows opened files and flags carried conflicts
sd conflicts              # ✅ list the carried conflicts as base/ours/theirs
sd resolve auth.ts -a origin/main   # ✅ clear one by ref, or edit the markers away
sd submit -d "..."        # ✅ land your work once reconciled
```

### Scenario 3 — Branchless daily loop ✅

Keep several independent lines of work without ever naming a branch.

```bash
sd stream create feature-x       # ✅ start a hidden line of work (detached HEAD on refs/sd/streams/*)
# edit files, group into changelists as usual …
sd submit -d "first step" # ✅ lands on feature-x, not on main
sd submit -d "second step"
sd history # ✅ smartlog: your streams + each one's unpushed stack
sd stream switch default         # ✅ hop back to your real branch; feature-x waits
sd stream                 # ✅ list your lines of work
```

You never typed branch nouns in the daily loop; branch creation or checkout stays
an explicit raw-git interop concern. See [`STREAMS.md`](./STREAMS.md).

## How to use this document

- **Designing a command or change?** Preserve the workflow guarantees. In
  particular, do not make reconciliation conditional on having no pending work.
- **Reviewing a PR?** Check that the documented workflow and command contract
  remain true.
