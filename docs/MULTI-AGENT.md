# Multi-agent workflows: many agents, one repo

This is soda's model for running **many coding agents on one repository at the
same time**, unattended, with git as the storage boundary but never the surface.
It is the multi-agent extension of the single-agent loop in
[`AGENTIC.md`](./AGENTIC.md): that doc drives one agent turn by turn; this doc is
about a swarm of them sharing a repo without corrupting each other's work.

The throughline is the same as everywhere in soda: **each agent works in soda's
primitives (streams, sidequests, changelists, chunks), and isolation and
convergence are first-class — never a manual git dance.**

Status legend: ✅ shipped & tested · 🚧 partial · 🎯 north star (designed, not
built). This doc marks the shipped primitives it builds on, and flags the
orchestration and enforcement layer that is still design.

---

## What this builds on (shipped primitives) ✅

Multi-agent soda is not a new engine. It is a set of rules layered on primitives
that already exist:

- **Sidequests** — a named, disposable linked worktree bound 1:1 to its own
  stream, sharing the git object store and `.sd/`. Starting and folding back are
  cheap local ref operations. This is the **per-agent isolation unit**. See
  [`SIDEQUEST.md`](./SIDEQUEST.md).
- **Stream locks** — while a sidequest is active it holds its stream as a
  **local-only lock**, making it the authoritative owner of that line of work.
  `sd pull` / `sd push` / `sd sync` are blocked from inside a sidequest.
- **First-class conflicts** — any fold-back records a durable conflict
  transaction resolved with `sd conflicts` → `sd resolve` → `sd continue`
  (or `sd abort`); nothing lands half-merged. See [`CONFLICTS.md`](./CONFLICTS.md).
- **Refresh-first fold-back + CAS lease** — `sd sidequest finish` refuses to touch
  the origin while the sidequest is stale, and the stream-ref prune is a
  compare-and-swap to the merged tip (`leaseFailed` if the sidequest advanced), so
  a fold-back never strands or clobbers concurrent work.
- **State safety under concurrency** — every state mutation runs under a
  `proper-lockfile` lock (`src/workspace/locks.ts`). Within a repo the CL counter,
  stream registry, and submit / merge / reconcile / resolve serialize on one
  repo-level workspace lock; per-worktree pending edits lock per worktree; the
  global sidequest registry (`~/.sd/sidequests.json`) has its own lock plus an
  atomic tmp-and-rename write. A crashed process's lock auto-frees after a 30s
  stale window, so a dead agent cannot deadlock the repo. **Concurrent agents
  cannot corrupt shared state.**
- **Divergence-union reconcile + CAS publish** — `sd pull` / `sd sync` reconcile
  a shared branch by append-only union and disjoint-path merge, and publish with
  a **fast-forward-only compare-and-swap push** that retries when another writer
  won the race. This is how multiple machines/agents converge one branch. See
  [`AGENTIC.md`](./AGENTIC.md#reconcile-shared-append-only-state-without-merge-noise).
- **Portable DPK packs** — every step is snapshottable to a `.dpk`, so a killed
  or handed-off agent's work survives outside any branch. See
  [`PACK-FORMAT.md`](./PACK-FORMAT.md).

The recurring point: **soda already enforces the structural invariants** (stream
lock, refresh-first, lease, CAS, no-partial-continue). The multi-agent model adds
*roles* and *capability boundaries* on top.

---

## Topology

The default shape is **workers in sidequests, one integrator on the origin**:

```text
             origin worktree (default / base stream)
                         │
        ┌────────────────┼────────────────┐
        │                │                │
   sidequest A      sidequest B      sidequest C      ← one per worker agent
   (stream A,       (stream B,       (stream C,          isolated worktree,
    lock A)          lock B)          lock C)            local-only stream lock
        │                │                │
   worker edits     worker edits     worker edits
   pack + submit    pack + submit    pack + submit    ← commits onto its stream
        │                │                │
        └──────── integrator: refresh → resolve → finish (one at a time) ───────┘
                         │
                    CAS fast-forward push  ← the only path to the remote
```

- **Workers** never see the remote (the stream lock blocks it). They build on
  their own stream and fold back locally.
- **The integrator** owns the origin worktree and the remote: it folds each
  sidequest back into the base stream one at a time, resolves any conflict inside
  that sidequest, then publishes with a CAS push.

---

## Roles

| Role | Owns | May do | Must not do |
| --- | --- | --- | --- |
| **Worker** | one sidequest (its own stream + worktree) | inspect; edit; `chunk`/`reopen`/`revert`; `pack`; `shelf`; `submit` onto its own stream; `sidequest refresh` + resolve **inside its own** sidequest | touch the remote (`pull`/`push`/`sync`); finish/abandon **any** sidequest; mutate the base stream or another worker's stream |
| **Integrator** | the origin worktree + the base stream | everything a worker may do, plus `sidequest finish`/`abandon`; `merge`; the remote (`pull`/`push`/`sync`) | run destructive history rewrites without an explicit grant (see below) |
| **Observer / reviewer** | nothing (read-only) | inspect only: `status`, `diff`/`vdiff`, `opened`, `chunks`, `conflicts`, `history`, `describe`, `journal`, `sidequest list` | any mutation |
| **Operator** (human/bootstrap) | the repo itself | `init`/`connect`/`clone`, `config`, `doctor --fix`, `update`, destructive `rewind`/recovery | — |

Roles are **capability sets**, not identities. One process can hold the
integrator role; another can hold a worker role; a swarm is many workers + one
integrator (or a small integrator pool serialized by the origin lock).

---

## Coordination invariants (normative)

These hold across every multi-agent run. A design that breaks one is wrong.

1. **One line of work per agent.** Each worker gets its own sidequest. Two agents
   never share a worktree or a stream. ✅ (enforced by sidequest identity + lock)
2. **No remote from inside a sidequest.** Workers cannot publish; only the
   integrator reaches the remote. ✅ (enforced by the stream lock)
3. **Fold-back is refresh-first and serialized.** `finish` refuses on a stale
   sidequest; fold-backs serialize on the repo-level workspace lock and the
   stream-ref prune is a CAS to the merged tip, so only one fold-back mutates the
   origin at a time and a racing prune fails closed. Conflicts are recorded and
   resolved **inside the folding sidequest's worktree**; the origin is never left
   half-merged. ✅
4. **Publish is fast-forward-only CAS.** The integrator's push either
   fast-forwards or fails loudly and retries after a `pull`; append-only shared
   state unions instead of conflicting. ✅
5. **Work is never silently dropped.** A killed or aborted agent's work survives
   as its sidequest stream and any `.dpk` packs; `sd abort` restores the
   pre-transaction worktree. ✅
6. **Least privilege.** An agent gets only the capabilities its role needs. soda
   does **not** enforce this with a role system (that would be bypassable via raw
   git and violate the plain-git principle). It is enforced *outside* soda — by
   topology, deployment, and the `sd-mcp` tool surface — see
   [Enforcement](#enforcement). 🚧

---

## Role → capability (tool-grant) matrix

This is the artifact that drives the eventual `sd-mcp` surface: each agent is
granted only the operation classes its role allows. Operation classes use soda's
own command `effect` tags (`read` / `write` / `network` / `local`).

| Capability class | Example `sd` operations | effect | Worker | Integrator | Observer |
| --- | --- | --- | :--: | :--: | :--: |
| Inspect | `status`, `diff`, `opened`, `chunks`, `conflicts`, `history`, `describe`, `journal`, `sidequest list` | read | ✅ | ✅ | ✅ |
| Author in own workspace | edit + `chunk`, `reopen`, `revert`, `pack`, `shelf` | local | ✅ | ✅ | — |
| Land onto own stream | `submit` | write | ✅ | ✅ | — |
| Resolve in own workspace | `conflicts`, `resolve`, `continue`, `abort` | local | ✅ | ✅ | — |
| Own a line of work | `sidequest start`/`refresh` (own), `stream` | local | ✅ (own) | ✅ | — |
| Fold back into base | `sidequest finish`/`abandon`, `merge` | local | — | ✅ | — |
| Talk to the remote | `pull`, `push`, `sync` | network | — | ✅ | — |
| Bootstrap / self-update | `init`, `connect`, `clone`, `update` | write/network | — | — | — |
| Destructive history | `rewind`, `revert -a` (wide), `undo`/`redo`, `recovery` | local | — | grant-only | — |

Read the columns as **default grants per role**. "grant-only" means default-deny;
hand it out explicitly when a run needs it.

---

## Enforcement

Enforcement is **layered, and soda deliberately owns only one layer.** Because the
repo stays plain git (Principle #3), any process with the filesystem and `git` can
run raw `git push` — soda cannot intercept that. And coding agents have shells by
nature. So a soda-level role/authz system would be **bypassable and spoofable**;
soda does **not** build one.

What each layer can actually deny:

| Layer | Denies what | Real when |
| --- | --- | --- |
| **soda structural invariants** ✅ | corruption, remote-from-sidequest, stale/partial fold-back, racing push | always — built and enforced |
| **Topology** ✅ | a worker publishing at all (the stream lock blocks `push`/`pull`/`sync` inside a sidequest); a worker's `rewind`/`revert -a` can only harm its own isolated line | always — a property of the model |
| **OS credential / network isolation** | any publish, via `sd` *or* raw `git` (the worker has no remote creds/network) | the real wall against malicious/compromised agents; a **deployment** concern, not a soda feature |
| **`sd-mcp` per-role allow-lists** | offering a worker a `network`/destructive tool at all | a **guardrail** against honest mistakes; only a wall if the agent has no raw shell |

**Threat model picks the wrapper, not soda's work.** For honest, cooperative
agents (the common case) the topology already blocks the main mistake and MCP
allow-lists cover the rest — no extra soda work. For malicious or compromised
agents, the only real wall is OS-level credential/network isolation of workers,
which is infrastructure, not a soda feature. Either way soda's contribution is
identical: its structural invariants plus the effect-tagged surface `sd-mcp`
projects. Default to the honest-mistake guardrails and add OS isolation as a
hardening step when you run lower-trust agents.

**Hard caveat:** MCP allow-lists are only a wall when the agent's *only* path to
version control is the MCP. A coding agent with a shell can always reach raw
`git`, so treat allow-lists as guardrails and put the real boundary at the OS
credential layer.

---

## Sidequest ownership and liveness

Each sidequest records an **`owner`** — a short id the coordinator assigns at
`sd sidequest start --owner <id>`. soda stores and reports it; it never interprets
it. This is written **once** at start (the registry is already written then), so it
adds **no per-command writes**.

Liveness is **derived on read, never stored and never heartbeated** (a heartbeat
would mean periodic writes, against soda's cheap-common-path design). `sd sidequest
list` projects a `lastActivity` from state soda already holds:

- **Primary — the sidequest stream tip's committer time.** Durable (a git commit,
  never rotates), and already resolved for `originAhead`. Answers "when did this
  line last make committed progress."
- **Optional enrichment — the latest journal event `ts` for the sidequest.** The
  journal already tags every command with `worktree` / `sidequest` + `ts`, so this
  is free, but it is a **bounded best-effort ring**: an idle sidequest's last event
  can be evicted, so treat it as a hint and fall back to the tip time.

**Reclamation is the coordinator's decision, not a soda timeout.** A clock cannot
tell a slow-but-alive worker (a long test run, a paused step) from a dead one, and
`abandon` *discards* a line — so auto-firing it on a timer risks throwing away live
work. The coordinator has the definitive signal (it spawned the worker and sees its
process exit); it calls the existing `abandon` / `finish` to reclaim, optionally
scoped by `--owner`. soda supplies the facts (`owner`, derived `lastActivity`); the
coordinator owns the trigger. Only a coordinator-less peer swarm would need
autonomous leases in soda — not this model.

---

## Failure and recovery

- **A worker dies mid-task.** Its sidequest (worktree + stream + any packs)
  persists — nothing is lost. But soda has **no liveness signal**: the entry stays
  `active` indefinitely, and reclamation is manual. The integrator sees it via
  `sd sidequest list` (non-zero `originAhead`) and must decide to `refresh` +
  `finish` it, or `abandon` it. By design the reclaim *decision* is the
  coordinator's, not a soda timer — see
  [Sidequest ownership and liveness](#sidequest-ownership-and-liveness).
- **A fold-back conflicts.** `refresh` records the conflict inside the sidequest;
  the origin is untouched until `continue`. Resolve there, then `finish`.
- **A publish races.** CAS push fails loudly; the integrator `pull`s (union
  reconcile) and retries. No force-push, no history rewrite.
- **An operation must be undone.** `sd abort` restores the pre-transaction
  worktree; `sd revert <change>` reverses a submitted change into a new pending
  changelist. Packs and recovery exports are the explicit restore artifacts.

---

## Worked example

```bash
# Integrator (origin worktree) spins up isolated lines for three workers.
sd sidequest start feat-parser
sd sidequest start feat-cli
sd sidequest start feat-errors

# Each worker runs in its own sidequest dir, with the normal single-agent loop.
# (worker for feat-parser)
cd "$(sd sidequest path feat-parser | jq -r .data[0].path)"
# ...edit...; sd pack default -o "$STEPS/01.dpk"; sd submit -d "parser: tokens"

# Integrator folds them back ONE AT A TIME, refresh-first, from the origin.
cd <origin-repo>
sd sidequest finish feat-parser --dry-run   # preview + staleness
sd sidequest refresh feat-parser            # if origin moved; resolve inside if conflicted
sd sidequest finish feat-parser             # 2-parent local merge, prunes the sidequest
# ...repeat for feat-cli, feat-errors...

# Integrator publishes the converged base once.
sd sync                                      # pull-union + CAS fast-forward push
```

Nobody typed `git worktree`, `git merge`, `git rebase`, or `git push`.

---

## What is built vs designed

- ✅ **Shipped primitives:** sidequests (isolated worktree + stream + local-only
  lock), first-class conflicts, refresh-first fold-back with a CAS lease,
  divergence-union reconcile + CAS publish, DPK packs, JSON-only effect-tagged
  commands.
- ✅ **Verified concurrency safety:** all state mutations serialize under
  `proper-lockfile` (repo-level workspace lock, per-worktree pending lock, global
  registry lock) with a 30s stale auto-free. Concurrent agents cannot corrupt
  shared state — this is the hard part and it is done.
- 🚧 **Partial — base-stream contention:** fold-backs serialize correctly, but on
  a *bounded retry* (~10s worst case) then fail, not a fair FIFO queue. A busy
  swarm can see finish failures rather than clean queueing; there is no
  backpressure signal.
- 🚧 **Decided — agent identity:** add a sidequest **`owner`** field (set once at
  `start --owner`, no interpretation). Per-op actor tagging on the journal is
  **deferred** until swarm debugging needs it. Today there is still no `actor`
  concept in soda.
- 🚧 **Decided — liveness / reclamation:** derive `lastActivity` on read (stream
  tip time, journal-enriched); no heartbeat, timer, or expiry in soda; the reclaim
  trigger is the coordinator's. Today `SidequestEntry` still has only `createdAt`,
  so the `owner` field and derived `lastActivity` are the net-new work. See
  [Sidequest ownership and liveness](#sidequest-ownership-and-liveness).
- ✅ **Decided — no roles in soda:** capability enforcement lives *outside* soda —
  topology (built) + OS credential isolation (deployment) + `sd-mcp` allow-lists
  (guardrails). soda keeps enforcing only its structural invariants. See
  [Enforcement](#enforcement).
- 🎯 **Missing — orchestration / assignment:** soda provides `sidequest start`,
  not a coordinator, queue, or scheduler that assigns lines to workers.

---

## Net-new soda work

The finalized model needs surprisingly little from soda itself — the isolation,
locking, conflict, and CAS primitives are already built. The actual code to write:

1. **Sidequest `owner`.** Add `--owner <id>` to `sd sidequest start`, store it once
   on the `SidequestEntry`, and report it from `sd sidequest list`. soda stores and
   reports the id; it never interprets it.
2. **Derived `lastActivity` in `sd sidequest list`.** A read-time projection from
   the sidequest stream tip's committer time, optionally enriched by the latest
   journal event `ts`. No new stored state, no heartbeat.
3. **`--owner` scope on `sd sidequest list` / `abandon`.** So a coordinator can
   find and bulk-reclaim a dead agent's lines.

Everything else is a **separate track**, not soda core:

- **`sd-mcp`** — the curated, effect-tagged tool surface + per-role allow-lists
  (driven by the [role → capability matrix](#role--capability-tool-grant-matrix)).
- **The coordinator** — assignment, liveness tracking, and the reclaim trigger live
  in the harness that spawns agents, not in soda.

And one **known product gap beyond multi-agent**: the integrator's publish path
stops at a branch push today. Stream → PR → iterate (Scenario 4) is north star, not
built (see [`../ROADMAP.md`](../ROADMAP.md)). It matters if "replace git" includes
the PR loop.

---

## Decisions

Resolved for this model (see the sections above for the mechanics):

1. **Integrator model — single.** One integrator owns the base stream and the
   remote; fold-backs serialize on the repo-level workspace lock.
2. **Base-stream contention — bounded-retry-then-fail, for now.** No FIFO queue or
   backpressure yet; revisit only if a busy swarm shows finish failures.
3. **Reclamation — coordinator-triggered, no soda timer.** `owner` stored once at
   `start`; `lastActivity` derived on read; no heartbeat/expiry.
4. **Identity — sidequest ownership only.** Per-op journal actor tagging deferred.
5. **Enforcement — no role system in soda.** Topology + OS credential isolation +
   `sd-mcp` allow-lists; the threat model picks the deployment wrapper, not soda's
   work.
6. **Conflict ownership — worker resolves in its sidequest (refresh-first).** The
   integrator only resolves when it chooses to `refresh` / `finish` a line itself.

## Open items

- **Per-op actor identity** — deferred; add only if swarm debugging needs
  attribution beyond sidequest ownership.
- **Base-stream fair queueing** — deferred; only if bounded-retry proves
  insufficient under load.
- **Deployment trust wrapper** — whether to add OS credential/network isolation is
  a per-deployment call driven by how much you trust the agents; it does not change
  soda.

---

## Related docs

- [`AGENTIC.md`](./AGENTIC.md) — the single-agent loop this extends.
- [`SIDEQUEST.md`](./SIDEQUEST.md) — the isolation primitive (start/refresh/finish/abandon, leases, locks).
- [`CONFLICTS.md`](./CONFLICTS.md) — the conflict transaction contract every fold-back uses.
- [`STREAMS.md`](./STREAMS.md) — the stream model workers and the base share.
- [`SCENARIOS.md`](./SCENARIOS.md) — the north-star scenarios this serves.
