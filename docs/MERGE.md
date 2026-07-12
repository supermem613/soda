# Merge & Conflict Experience — design + shipped status

Status: **implemented** (the engine, transactions, by-ref / by-chunk resolve,
the vdiff 3-pane resolver, and the `tripleHash` rerere cache are shipped and
tested). This document defines the shapes for the world-class
conflict-resolution and merge experience in soda and remains the design
companion to [`STREAMS.md`](./STREAMS.md). The two gaps it set out to close are
now closed:

- **Gap #1 — local stream merge** (`sd merge <stream>`): combine one local
  stream into another without a remote round-trip. ✅ shipped.
- **Gap #2 — stream↔remote-branch true divergence**: `sd pull` on a bound stream
  records a union merge (instead of refusing) when both the stream and
  `origin/<remoteBranch>` have diverging commits. ✅ shipped.

Both gaps are the **same primitive**: a merge of two arbitrary tips that
**records** conflicts instead of aborting. External mergetool and AI-assisted
resolution remain deferred; the structured sides are the contract they will
drive.

### Clean bound default-stream divergence repair

If a bound default stream has diverged from its remote branch, repair it through
`sd` without any raw git commands. Preview the merge first with `sd pull -n` or
`sd sync -n`. The preview reports the current tip, incoming tip, merge base,
ahead and behind counts, the binding remote, the binding remote branch,
`worktreeUpdated: false`, and `published: false`. When the preview is
acceptable, run `sd pull` or `sd sync` to record the pending merge transaction.
Resolve any conflicts with `sd conflicts` and `sd resolve`, then finalize with
`sd continue`. No raw git is needed. If you want the journal detail for the
repair, look at the returned `eventId` and the operation detail.

---

## 1. The one decision that shapes everything

A conflicted merge in soda is **transient**: conflicts live in a versioned
workspace record, never inside commits, and `sd submit` is blocked until they are
resolved. We deliberately keep that invariant rather than adopting jj's
conflicts-in-commits model.

> **Constraint triangle.** You cannot have all three of:
> (1) jj-grade model power (conflicts stored in commits, propagating across
> rebases, N-way); (2) incremental low cost; (3) soda's transient
> resolve-before-submit invariant. We pick **(2) + (3)** and buy jj-grade
> *experience* (not model power) on top.

| Approach | What it is | Verdict |
| --- | --- | --- |
| A. Engine-first minimal | Record a conflict instead of aborting; keep the transient gate | Floor (a subset of C) |
| **C. A + jj-grade UX + resolution-as-data** | A, plus the merge-transaction spine, ref-grounded naming (identity over convention), per-hunk resolution, 3-way vdiff, and a content-addressed resolution cache | **Chosen** |
| B. Full jj model | Conflicts as first-class objects stored in commits | Rejected: breaks the transient invariant, ~10x cost, git interop risk |

### Design pillars

Three load-bearing commitments the whole design serves:

1. **Transient, resolve-before-submit.** Conflicts live in a versioned workspace
   record, never in commits; submit is blocked until they clear.
2. **One engine, one funnel.** A single `mergeTips` primitive and a single
   `applyResolution` writer back every gap and every surface.
3. **Resolution-as-data.** Both the conflict and its resolution are structured,
   content-addressed JSON, so resolution becomes shareable, shippable capital
   rather than labor that evaporates. This is soda's moat (see section 8) and the
   reason naming is grounded in data, not convention (see section 2).

---

## 2. Naming: identity over convention

soda's internal record uses git's `base / ours / theirs`. `ours/theirs` is a
positional **convention** that flips meaning by operation and confuses humans and
LLM agents alike. The two sides of a merge are symmetric in **role** but
asymmetric in **identity**, so there is no good symmetric word pair:

- `ours/theirs` flips (`sd merge` vs `sd pull`).
- `local/remote` is wrong when both sides are local streams (gap #1).
- `current/incoming` is a role, not a name.

The fix is to name each side by its **identity (its ref)**, never its position.

- **Label each side by its ref.** `stream feature-a`, `stream feature-b`,
  `origin/main`, `main`, or a short sha. This is the name everywhere — CLI
  messages, JSON, vdiff — and the selector you resolve by.
- **Mark exactly one side `current`** — the one your worktree/HEAD is on, the one
  that advances when the merge finalizes. It is a derived flag (where HEAD
  points), not a name you assign.
- **`location: local | remote`** is a data *property* on each side (always in
  JSON, used in prose where it helps). It is never the side's name.
- **base** is the merge-base commit (the ancestor). **result** is your working
  file, the resolution draft.

```ts
interface SideRef {
  ref: string | null;   // refs/sd/streams/feature-a | refs/remotes/origin/main | refs/heads/main | null
  name: string;         // "stream feature-a" | "origin/main" | "main" | "<sha>"
  kind: "stream" | "remote" | "branch" | "commit";
  location: "local" | "remote";
  current: boolean;     // exactly one side is the checked-out destination
  commit: string;       // the tip sha — the data
}
```

Orientation rides the **verb**; identity rides the **names**:

- gap #2: "Merging **origin/main** into **stream feature-a** (base `1a2b3c4`)."
- gap #1: "Merging **stream feature-b** into **stream feature-a** (base `1a2b3c4`)."

Resolve by ref name — identical for local↔remote and local↔local, never flips:

```
sd resolve src/foo.ts --accept feature-b       # take a local stream side
sd resolve src/foo.ts --accept origin/main     # take a remote side
sd resolve src/foo.ts --accept base            # take the ancestor
sd resolve src/foo.ts --manual                 # edit RESULT yourself
```

Machine-readable shape (an agent reads concrete refs + shas, never ours/theirs):

```json
{
  "base": { "commit": "1a2b3c4" },
  "sides": [
    { "name": "stream feature-a", "ref": "refs/sd/streams/feature-a", "location": "local", "current": true,  "commit": "..." },
    { "name": "stream feature-b", "ref": "refs/sd/streams/feature-b", "location": "local", "current": false, "commit": "..." }
  ],
  "result": { "kind": "working_file", "path": "src/foo.ts" }
}
```

When a truly generic word is unavoidable (an abstract doc, a vdiff column header
before refs are known), use **`current`** and **`other`** — "other" is never
misleading, unlike "remote" (wrong for local↔local) or "theirs" (a convention).

### Why this is data, not convention

Identity is `ref → commit → bytes`. The only role is the single `current` flag,
itself derived from where HEAD points. And the resolution cache key
`tripleHash = sha256(base | ours | theirs)` is pure content — the sides have no
positional identity in the cache at all. `ours/theirs` never appears in the
model, the JSON, or the cache. Naming is grounded in data the same way the moat
is.

---

## 3. Layered architecture

```mermaid
flowchart TB
  subgraph L5["L5 — Resolution surfaces (thin clients)"]
    CLI["CLI: sd merge / sd resolve --accept <ref> | --manual / sd conflicts"]
    MT["mergetool adapter: base/current/other/result temp files"]
    VD["vdiff: 3-way renderMerge + /action resolve"]
    AI["sd resolve --ai: feed the triple to an agent"]
  end
  subgraph L4["L4 — Resolution funnel (the ONE writer)"]
    AR["applyResolution(ctx, ResolutionInput)"]
  end
  subgraph L3["L3 — Conflict model + transaction store"]
    CR["conflicts.json v2 (CarryConflict + origin + labels + hunks + tripleHash)"]
    TX["merge-transaction workspace record (parents, target ref, observed remote tip)"]
  end
  subgraph L2["L2 — Merge engine (the ONE shared primitive)"]
    ME["mergeTips({ancestor, current, incoming}) -> clean | conflicted | fatal"]
  end
  subgraph L2b["L2' — Resolution cache (rerere, optional)"]
    RC["tripleHash -> resolved bytes (shareable, travels via relay/packs)"]
  end
  L1["L1 — git plumbing: merge-file, hash-object, write-tree, commit-tree, update-ref"]

  CLI --> AR
  MT --> AR
  VD --> AR
  AI --> AR
  AR --> CR
  AR --> TX
  AR -. populates .-> RC
  AR --> ME
  ME --> CR
  ME -. consults .-> RC
  ME --> L1
```

Lower layers know nothing of upper layers. **No surface writes the store
directly** — they all go through `applyResolution`, which is the single place
that encodes the crash-atomicity and lock invariants.

---

## 4. The merge engine spine — `mergeTips`

Both `divergence.ts` (branch reconcile) and `reapplyCarried` (stream rebase
carry) collapse into one primitive, relocated into a new `src/merge/` module and
exported:

```ts
mergeTips(
  tips:   { base: string | null; ours: string; theirs: string },   // commit/tree shas
  opts:   { produce: "commit" | "tree"; labels; origin; scratchIndex; rerere? },
): MergeResult

type MergeResult =
  | { kind: "clean";      sha: string; stats }                       // merge commit or tree
  | { kind: "conflicted"; partialTree: string;                       // cleanly-merged paths
                          conflicts: CarryConflict[];                // never written by the engine
                          markerWrites: Array<{ repoRel; bytes }> }  // caller flushes, preserving viewFlushed order
  | { kind: "fatal";      code; paths; message }
```

- Inputs are purely refs + labels — no knowledge of "stream" vs "branch". #1 and
  #2 are one call each.
- `produce` is the only mode dial: merges produce a commit; carry-rebase produces
  a tree per cherry-pick step.
- The engine **never writes the worktree**. It returns records + deferred marker
  bytes so the caller preserves the `viewFlushed` ordering (record first, markers
  second, flip flag third, under the SIDECAR lock).
- `partialTree` lets vdiff show the cleanly-merged shape
  immediately, even while some paths conflict.

---

## 5. The conflict record (v2) and the merge transaction

`conflicts.json` bumps to **v2, additive**; v1 migrates in place on first write,
unknown versions fail loud.

```ts
interface CarryConflictV2 {
  // v1, unchanged
  path; cls; base; ours; theirs; materialized?; viewFlushed?; createdAt;
  // v2 (additive)
  origin;          // who produced it: stream-merge | branch-divergence | stream-rebase | ...
  currentRef;      // SideRef for the side you're on ("ours"): {ref,name,kind,location,commit}
  otherRef;        // SideRef for the side being merged in ("theirs")
  tripleHash;      // sha256(base | ours | theirs) — the resolution-cache key
  hunks?;          // optional per-hunk resolution state (Phase 3)
}
```

A conflicted merge is a **durable transaction**, not just per-file conflicts.
Without it, a resolved merge would finalize as a 1-parent commit and silently
drop the merged parent. The transaction record stores exactly what finalize
needs:

```ts
interface MergeTransaction {
  version: 1;
  id: string;
  origin;                 // same taxonomy as the conflict record
  currentCommit: string;  // the "ours" tip being merged
  incomingCommit: string; // the "theirs" tip being merged
  base: string | null;    // merge base
  targetRef: string;      // refs/sd/streams/<name> or refs/heads/<branch>
  remote?: { name: string; branch: string; observedTip: string }; // for #2 CAS
  createdAt: string;
}
```

### Merge state machine

```mermaid
stateDiagram-v2
  [*] --> clean
  clean --> conflicted: mergeTips returns conflicted\n(records + transaction written)
  clean --> merged: mergeTips clean\n(advance targetRef to 2-parent commit)
  conflicted --> conflicted: sd resolve one file\n(more remain)
  conflicted --> ready: last conflict cleared\n(applyResolution returns readyToFinalize)
  conflicted --> clean: sd merge --abort\n(drop records + transaction, restore tips)
  ready --> merged: finalize: build 2-parent commit\nCAS target ref (refuse if remote moved)
  ready --> conflicted: remote advanced (re-merge)\nor stale-resolution refuse
  merged --> [*]
```

The `blocked` and `nextActions` of this machine are emitted as machine-readable
JSON so an agent never has to infer state from prose:

```json
{
  "state": "conflicted",
  "operation": "stream_merge",
  "base": { "commit": "1a2b3c4" },
  "sides": [
    { "name": "stream feature-a", "ref": "refs/sd/streams/feature-a", "location": "local", "current": true },
    { "name": "stream feature-b", "ref": "refs/sd/streams/feature-b", "location": "local", "current": false }
  ],
  "blocked": ["submit"],
  "nextActions": ["sd conflicts", "sd resolve <file> --accept <ref>", "sd merge --abort"],
  "files": [{ "path": "src/foo.ts", "status": "unresolved" }]
}
```

---

## 6. The resolution funnel — `applyResolution`

Every surface ends here; it is the only writer that clears a record.

```ts
type ResolutionInput =
  | { kind: "take-ref";      path; ref: string | "base" }   // accept a side BY ITS REF NAME
  | { kind: "take-bytes";    path; bytes }      // user-edited / mergetool RESULT
  | { kind: "take-worktree"; path }             // today's sd resolve semantics
  | { kind: "take-hunk";     path; hunkId; choice: string }  // choice = ref name; Phase 3
  | { kind: "abort";         path? };           // path absent = abort whole merge

applyResolution(ctx, input): {
  status: "resolved" | "partial" | "aborted" | "needs-markers";
  remainingConflicts: number;
  readyToFinalize?: { mergeCommit: string };    // set when the last record clears
}
```

Guarantees (today scattered across `resolve.ts`, `conflictHeal.ts`,
`reconcileShared.ts`, now in one function): take the SIDECAR lock once; heal
crash-interrupted materialization first; refuse a `take-worktree` while markers
remain; write resolved bytes then clear the record in a single atomic store
write; populate the resolution cache; on the last cleared record for a
merge-producing origin, build the 2-parent commit from the partial tree +
resolved blobs and return it as `readyToFinalize`.

---

## 7. Surfaces

### CLI

```
sd merge <stream>                 # gap #1: merge a local stream into the current one
sd resolve <file>                 # accept the current worktree (markers must be gone)
sd resolve <file> --accept <ref>  # accept a side by ref: feature-b | origin/main | base
sd resolve <file> --manual        # edit RESULT yourself
sd resolve <file> --tool [name]   # hand the three sides to an external merge tool
sd resolve <file> --ai            # hand the triple to an agent (Phase 3)
sd merge --abort | --continue
sd conflicts                      # instruction-bearing: state, sides, blocked, next steps
```

### Manual merge via external editor / mergetool

A standard git-mergetool-style contract over the structured sides, so existing
user configs port over. The four positional slots map to the git contract
(`$BASE` / `$LOCAL` / `$REMOTE` / `$MERGED`); soda fills `$LOCAL` from the
`current` side and `$REMOTE` from the `other` side:

```mermaid
sequenceDiagram
  participant U as sd resolve --tool
  participant S as soda
  participant T as external tool (VS Code / kdiff3 / vimdiff)
  S->>S: read CarryConflict for <file>
  S->>S: write base / current / other / result temp files ($BASE/$LOCAL/$REMOTE/$MERGED)
  S->>T: spawn tool with the four paths
  T->>S: tool writes result, exits
  S->>S: applyResolution(take-bytes: result)
  S->>S: clear record, cleanup temps
```

### vdiff — 3-way merge surface

The existing vdiff `/data` + `/action` loop, window launch, and token auth are
reused unchanged. The renderer gains a `kind: "merge"` header record plus one
`kind: "mergeChunk"` record per conflict region, and a 3-pane (base / current /
other) + result view; the panes are headed by the side **ref names** (`stream
feature-a`, `origin/main`), with per-chunk **Accept <ref>** buttons. Because the
`/action` body cap is 64KiB, resolutions are **small semantic actions**
(accept-ref / accept-chunk), never whole-file POSTs; large files route to the
mergetool path. Both actions funnel through the single `applyResolution`, so a
vdiff accept is byte-identical to `sd resolve --accept` / `sd resolve --chunk`.

```json
{ "action": "resolveTakeRef",   "path": "src/foo.ts", "ref": "feature-a" }
{ "action": "resolveTakeChunk", "path": "src/foo.ts", "chunk": "c3", "ref": "origin/main" }
```

---

## 8. The moat: resolution-as-data

soda is the only system that is agent-first, JSON-first, content-addressed, and
relay-capable at once. The `{base, ours, theirs}` triple is therefore both a
perfect LLM input and a portable cache key. One keystone field — `tripleHash` —
turns conflict resolution from labor that evaporates into capital that
accumulates.

```mermaid
flowchart LR
  C["conflict: {base, current bytes, other bytes}"] --> H["tripleHash = sha256(...)"]
  H --> Q{"cache hit?"}
  Q -->|yes, exact| AUTO["auto-apply resolved bytes\n(deterministic; verifier-gated)"]
  Q -->|no| R["resolve: human / mergetool / sd resolve --ai"]
  R --> REC["record (tripleHash -> bytes + provenance)"]
  REC -. travels via relay / packs .-> TEAM["team cache: every machine reuses it"]
  REC --> CORPUS["self-generating eval / training corpus"]
```

Guards: auto-apply only on an exact cached-triple match (deterministic) or
high-confidence + a passing verifier (build/test). Every cache record is signed
and attributed (which agent or human, when, verified) so a bad resolution cannot
silently propagate. Per-hunk hashing multiplies the cache hit-rate, so per-hunk
resolution is the cache amplifier, not UX garnish.

---

## 9. Phasing

```mermaid
flowchart LR
  P0["Phase 0\nRefactor only\nextract+export mergeTips\n+ applyResolution\nzero behavior change"]
  P1["Phase 1\nv2 store + MergeTransaction\nrecord-instead-of-throw\nwire #2 branch-divergence first\n+ sd resolve --current/--incoming"]
  P2["Phase 2\nsd merge <stream> (#1)\nfalls out of the same engine"]
  P3["Phase 3\njj-grade UX + moat\nper-hunk + dynamic markers\n3-way vdiff + mergetool\ntripleHash cache + sd resolve --ai"]
  P0 --> P1 --> P2 --> P3
```

- **#2 before #1**: branch divergence dead-ends real users today and reuses all
  proven plumbing; #1 is the same engine with a different pair of tips.
- The gating first step is a **RED component test for the pending-merge
  finalize path** (records one conflict + a transaction, markers materialize,
  submit refuses, `sd resolve --current` clears, submit produces a correct
  2-parent merge commit, crash-safe). It stays red until Phase 1 lands and is the
  executable spec.

---

## 10. Test strategy (TDD: unit / component)

Every phase is built test-first across unit and component layers; conflicts are
exercised at each layer, not only at the component boundary.

### Unit (pure functions; tmp repo only where git is needed)

- `mergeTips` classification: clean union, apply-current-only, apply-other-only,
  identical-change, append-union; and the conflict shapes — edit/edit same
  region, add/add, delete/modify, modify/delete. Assert it **returns** conflicted
  records (never throws) and `partialTree` applies the clean paths.
- `threeWayMergeBlob`: marker bytes per conflict shape; **dynamic marker length**
  when content already contains `<<<<<<<` runs.
- `tripleHash`: stable over `{base, ours, theirs}` including null sides; same
  bytes → same hash; per-hunk hashing.
- `SideRef` labeling: stream / remote / branch / commit → correct `name`,
  `location`, and the single `current` flag.

### Component (one store or seam, tmp workspace, no full CLI)

- `conflicts.json` v2: round-trip, v1→v2 in-place migration, fail-loud on an
  unknown version.
- `MergeTransaction` sidecar: write/read; **finalize builds a 2-parent commit**
  with the recorded parents; **CAS refuses** when `observedTip` ≠ the current
  remote tip.
- `applyResolution` funnel: take-ref (by ref name), take-bytes, take-worktree,
  take-hunk, abort — each clears exactly one record under the SIDECAR lock;
  `readyToFinalize` set on the last record; refuses take-worktree with markers.
- resolution cache: record + lookup by `tripleHash`; exact-match auto-apply;
  provenance fields present and signed.
- vdiff: a `kind:"merge"` record renders 3 panes headed by ref names; the
  `resolveTakeRef` / `resolveTakeChunk` handlers call `applyResolution`; a large
  file routes to mergetool (no body over 64KiB).
- crash-atomicity: a kill between record-write and marker-write → heal
  re-materializes from the record (the `viewFlushed:false` signature).

### Component (built CLI against a bare remote / two local streams; JSON asserted)

- **#2 branch divergence (the gating test):** a stream and `origin/<branch>` both
  edit the same line → records exactly one conflict **+ a `MergeTransaction`**
  (both merging commits, target ref, observed remote tip) → markers materialize →
  **submit/pack refuse** → `sd resolve --accept <ref>` clears → submit yields a
  **correct 2-parent merge commit** (never a 1-parent commit that drops the
  merged parent); crash-safe across a kill between record-write and marker-write.
- **#1 `sd merge`:** two local streams conflict → same record shape; the source
  stream is unchanged; the current stream is recoverable; the submit gate holds.
- **resolve-by-ref:** `--accept <localStream>`, `--accept origin/<branch>`,
  `--accept base`, `--manual` each produce the right bytes and clear the record.
- **stale resolution (CAS):** the remote advances mid-resolve → finalize refuses
  or re-merges; never a blind push.
- **conflict split across changelists:** resolve + submit one CL leaves no orphan
  record and no marker text behind.
- **mergetool:** a fake tool writes `result` → the record clears.
- **rerere reuse:** the same triple recurs → the cached resolution auto-applies
  (verifier-gated).

The **gating first test** is the #2 branch-divergence round-trip above, including
the crash-kill assertion. It is written before any engine change and stays RED
until the engine + `MergeTransaction` land — it is the executable spec for
Phase 1.

---

## 11. Invariants the design must preserve

1. **Versioned, fail-loud stores** — `conflicts.json` v1→v2 migrates in place;
   unknown versions raise. Same for the transaction and cache workspace records.
2. **Crash-atomicity via `viewFlushed`** — record first, markers second, flip the
   flag third, under the SIDECAR lock; `healCarriedConflicts` recovers. The
   engine never writes the worktree; `applyResolution` is the only record-clearer.
3. **Resolve-before-submit** — submit/pack keep refusing any carried conflict;
   `sd merge --continue` clears records by finalizing, it never bypasses the gate.
4. **Outer carry guard, inner SIDECAR lock** — every new caller nests the same
   way as `runReconcile` does today.
5. **Blob-level finish, filter-aware materialization** — `sidequest finish`
   folds the committed stream tip, so the propagated content is always the
   committed blob, never raw worktree bytes. Its cleanliness gate compares each
   dirty path's clean-filtered hash to HEAD's blob OID, so a worktree that only
   diverges in EOL/smudge form (identical blob OID) is tolerated rather than
   treated as a real change. Restores to the worktree materialize through git's
   filters (`git cat-file --filters`), matching a native `git checkout`. Audit
   drift by comparing blob OIDs, not raw file bytes.

---

## 12. Out of scope (deliberately)

- Conflicts stored inside commits (the jj model) — breaks invariant 3.
- N-way merges (more than 2 sides) — soda has no stack-of-stacks need yet.
- Rebase that propagates conflicts forward across a stack.
- AST / semantic merge (mergiraf) — a pluggable strategy slot later.
- Renames as first-class — today treated as add + delete.

The clean shape is **one two-tip merge primitive, one resolution funnel, one
conflict record + transaction** — every user-visible surface is a renderer over
that. Build the spine first and the surfaces become almost trivial.
