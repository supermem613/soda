# Multi-agent workflows: many agents, one repo

This is soda's model for running **many coding agents on one repository at the
same time**, unattended, with git as the storage boundary but never the surface.
It is the multi-agent extension of the single-agent loop in
[`AGENTIC.md`](./AGENTIC.md): that doc drives one agent turn by turn; this doc is
about a swarm of them sharing a repo without corrupting each other's work.

The throughline is the same as everywhere in soda: **each agent works in soda's
primitives (streams, sidequests, changelists, chunks), and isolation and
convergence are first-class — never a manual git dance.**

Current status: **multi-agent ready as the version-control substrate**. soda does
not include a task scheduler, and that is intentional: a multi-agent run is
driven by whatever harness, human, or supervisor starts agents and assigns work.
soda's job is to make each line isolated, recoverable, and safe to fold back.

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
  Local-only sidequests keep remote operations separate; a PR-backed sidequest
  permits ordinary bound `sd sync` (pull the bound source branch, then push the
  bound review branch), a separate exact recorded PR-target pull, and argumentless
  push. Unrelated branches and remotes are rejected before fetch.
- **First-class conflicts** — any fold-back records a durable conflict
  transaction resolved with `sd conflicts` → `sd resolve` → `sd continue`
  (or `sd abort`); nothing lands half-merged. See [`CONFLICTS.md`](./CONFLICTS.md).
- **Refresh-first fold-back + CAS lease** — `sd sidequest finish` refuses to touch
  the origin while the sidequest is stale, and the stream-ref prune is a
  compare-and-swap to the merged tip (`leaseFailed` if the sidequest advanced), so
  a fold-back never strands or clobbers concurrent work.
- **State safety under concurrency** — every Soda state mutation runs under a
  shared OS file-lock engine (`src/locks.rs`, backed by `std::fs::File::try_lock()`
  with sibling `.owner` JSON metadata recording PID, process start time, host,
  boot time, command, resource, and age). Locks are narrowly scoped and acquired
  in a fixed global order to prevent deadlocks: global sidequest registry
  (`<profile>/sidequests.json.lock`), per-file config
  (`<parent>/<config-file>.lock`), per-worktree lock
  (`.sd/worktrees/<worktree>/.lock`), repository shelf domain
  (`.sd/shelves/.lock`), target ref (`.sd/locks/refs/<sha1>.lock`), undo
  history (`.sd/journal/undo/.lock`), per-review-session writer lock
  (`<common-git-dir>/soda-review-writer-locks/<sha1>.lock`), and hooks
  directory lock (`<hooks-dir>/.lock`). When a holder process crashes or is
  killed, the OS releases its file lock immediately with zero stale wait; live
  contention reports the owning PID, command, resource, and age. For Git's
  `index.lock`, Soda writes companion `index.lock.soda-owner` metadata so
  normal commands auto-reclaim a proved-dead Soda lock once while failing
  closed on live Soda, cross-host, or foreign Git locks (foreign locks retain
  age-based cleanup in `sd doctor fix`). **Concurrent agents cannot corrupt
  shared state.**
- **Divergence-union reconcile + CAS publish** — `sd pull` / `sd sync` reconcile
  a shared branch by append-only union and disjoint-path merge, and publish with
  a **fast-forward-only compare-and-swap push** that retries when another writer
  won the race. This is how multiple machines/agents converge one branch. See
  [`AGENTIC.md`](./AGENTIC.md#reconcile-shared-append-only-state-without-merge-noise).
- **Portable DPK packs** — every step is snapshottable to a `.dpk`, so a killed
  or handed-off agent's work survives outside any branch. See
  [`PACK-FORMAT.md`](./PACK-FORMAT.md).

The recurring point: **soda already enforces the structural invariants** (stream
lock, refresh-first, lease, CAS, no-partial-continue). The multi-agent model names
the roles a driver should use; it does not require soda to become the driver.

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

- **Workers** in local-only sidequests never see the remote (the stream lock
  blocks it). A worker in a PR-backed sidequest may use the guarded recorded
  binding, resolve its branch-divergence transaction, and push argumentlessly
  to that binding; it still cannot use an unrelated branch or remote.
- **The integrator** owns the origin worktree and the remote: it folds each
  sidequest back into the base stream one at a time, resolves any conflict inside
  that sidequest, then publishes with a CAS push.

---

## Roles

| Role | Owns | May do | Must not do |
| --- | --- | --- | --- |
| **Worker** | one sidequest (its own stream + worktree) | inspect; edit; `chunk`/`assign`/`revert`; `pack`; `shelf`; `submit` onto its own stream; `sidequest refresh` + resolve **inside its own** sidequest; in a PR-backed sidequest, bound-source `sync`, exact recorded PR-target pull, `resolve`/`continue`, argumentless `push`, and explicit target-metadata `push` | touch an unrelated branch or remote; use remote commands from a local-only sidequest; finish/abandon **any** sidequest; mutate the base stream or another worker's stream; `stream compact` without an explicit grant |
| **Integrator** | the origin worktree + the base stream | everything a worker may do, plus `sidequest finish`/`abandon`; `merge`; the remote (`pull`/`push`/`sync`); `stream compact` only with an explicit grant | run destructive history rewrites (`stream compact`, raw filter-repo) without an explicit grant (see below) |
| **Observer / reviewer** | nothing (read-only) | inspect only: `status`, `diff`/`vdiff`, `opened`, `chunks`, `conflicts`, `history`, `describe`, `journal`, `sidequest list` | any mutation |
| **Operator** (human/bootstrap) | the repo itself | `init`/`connect`/`clone`, `config`, `doctor fix`, `update`, destructive `rewind`/recovery | — |

Roles are **capability sets**, not identities. One process can hold the
integrator role; another can hold a worker role; a swarm is many workers + one
integrator (or a small integrator pool serialized by the origin lock).

---

## Coordination invariants (normative)

These hold across every multi-agent run. A design that breaks one is wrong.

1. **One line of work per agent.** Each worker gets its own sidequest. Two agents
   never share a worktree or a stream. ✅ (enforced by sidequest identity + lock)
2. **No unrestricted remote from inside a sidequest.** Local-only workers keep
   remote operations separate; in a PR-backed sidequest, `sd pull` and ordinary
   bound `sd sync` use the sidequest stream's bound remote. Sync runs against only
   the bound source branch, while a PR-backed worker may use the exact recorded PR
   target as a separate pull. A different branch or remote is rejected before fetch. Publishing
   uses the bound push or the executable `sd push <branch> -t <target>`
   command with recorded target provenance. Supplying `-t` records explicit
   provenance; omitting it records repository-default provenance. ✅ (enforced by
   the stream lock)
3. **Fold-back is refresh-first and serialized.** `finish` refuses on a stale
   sidequest; fold-backs serialize on the target worktree and ref locks (plus
   the global sidequest registry lock during registration updates) and the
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
6. **Least privilege is outside the version-control engine.** An agent gets only
   the capabilities its role needs. soda does **not** enforce this with a role
   system (that would be bypassable via raw git and violate the plain-git
   principle). The practical boundary is topology, deployment, and optional
   `sd-mcp` tool grants — see [Enforcement](#enforcement). ✅

---

### PR-backed worker loop

For a worker assigned to a PR-backed sidequest, the stream lock permits the
recorded review binding but not arbitrary remote selection:

```bash
sd pull                                     # bound source/review branch
sd sync                                     # ordinary bound pull + push
sd pull main                                # separate exact recorded PR target
sd conflicts -l                       # if branch divergence is reported
sd resolve <path> -u                 # or -i / -r base
sd continue                                 # only after resolving reported conflicts
sd push                                     # argumentless push to the bound review binding
```

Ordinary `sd sync` uses only the bound source branch and then pushes the bound
review branch. The explicit target must be a separate pull of the exact recorded
PR target; a different branch or remote is rejected before fetch. The pull
preserves the review binding. Clean divergence finalizes locally without leaving
transaction files opened; only conflicts require `sd continue`. Argumentless push
publishes through it. A worker may
also use `sd push <branch> -t <target>` for explicit target metadata;
supplying `-t` records explicit provenance, while an omitted target records
repository-default provenance.
A successful push marks the active sidequest `published`. `sd sidequest finish`
refuses a published sidequest, so it cannot finish locally. The coordinator's
terminal choices are `sd sidequest close <name>` or `sd sidequest abandon <name>`.
`target-contained` is an allowed fast-forward result whose following argumentless
`sd push` may empty the review. If a bound `sd sync` conflicts, resolve it and run
`sd continue`; that finalizes and publishes the bound review branch, so do not run
`sd sync` again.

---

## Role → capability (tool-grant) matrix

This matrix is the policy a driver should apply when it starts agents. Each
agent should receive only the operation classes its role allows. Operation
classes use soda's own command `effect` tags (`read` / `write` / `network` /
`local`).

| Capability class | Example `sd` operations | effect | Worker | Integrator | Observer |
| --- | --- | --- | :--: | :--: | :--: |
| Inspect | `status`, `diff`, `opened`, `chunks`, `conflicts`, `history`, `describe`, `journal`, `sidequest list` | read | ✅ | ✅ | ✅ |
| Author in own workspace | edit + `chunk`, `assign`, `revert`, `pack`, `shelf` | local | ✅ | ✅ | — |
| Land onto own stream | `submit` | write | ✅ | ✅ | — |
| Resolve in own workspace | `conflicts`, `resolve`, `continue`, `abort` | local | ✅ | ✅ | — |
| Own a line of work | `sidequest start`/`refresh` (own), `stream` | local | ✅ (own) | ✅ | — |
| Fold back into base | `sidequest finish`/`abandon`, `merge` | local | — | ✅ | — |
| Talk to the remote | bound `sync` (bound-source pull + push), exact recorded PR-target `pull`, argumentless or target-metadata `push` for a PR-backed sidequest | network | ✅ (PR-bound only) | ✅ | — |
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
| **Topology** ✅ | a local-only worker publishing or switching streams; in a PR-backed sidequest, ordinary bound `sd sync` and the exact recorded-target pull are allowed while unguarded pull targets are rejected; a worker's `rewind`/`revert -a` can only harm its own isolated line | always — a property of the model |
| **OS credential / network isolation** | any publish, via `sd` *or* raw `git` (the worker has no remote creds/network) | the real wall against malicious/compromised agents; a **deployment** concern, not a soda feature |
| **`sd-mcp` per-role allow-lists** | offering a worker a `network`/destructive tool at all | a **guardrail** against honest mistakes; only a wall if the agent has no raw shell |

**Threat model picks the wrapper, not soda's work.** For honest, cooperative
agents (the common case) the topology already blocks the main mistake: workers in
sidequests cannot publish. For malicious or compromised agents, the only real
wall is OS-level credential/network isolation of workers, which is
infrastructure, not a soda feature. Either way soda's contribution is identical:
structural invariants plus an effect-tagged command catalog. Optional `sd-mcp`
can project that catalog into stricter tool grants when the host can enforce
them.

**Hard caveat:** MCP allow-lists are only a wall when the agent's *only* path to
version control is the MCP. A coding agent with a shell can always reach raw
`git`, so treat allow-lists as guardrails and put the real boundary at the OS
credential layer.

---

## Sidequest ownership and liveness

Shipped behavior: each sidequest records an **`owner`** — a short id supplied at
`sd sidequest start -O <id>`. A driver can use it to group sidequests by
worker, attempt, or run. soda stores and reports it; it never interprets it. This
is written **once** at start (the registry is already written then), so it adds
**no per-command writes**.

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

**Reclamation is the driver's decision, not a soda timeout.** A clock cannot tell
a slow-but-alive worker (a long test run, a paused step) from a dead one, and
`abandon` *discards* a line — so auto-firing it on a timer risks throwing away
live work. The process runner, human operator, or external supervisor has the
definitive signal; it calls the existing `abandon` / `finish` to reclaim,
optionally scoped by `-O`. soda supplies the facts (`owner`, derived
`lastActivity`); the driver owns the trigger.

---

## Failure and recovery

- **A worker dies mid-task.** Its sidequest (worktree + stream + any packs)
  persists — nothing is lost. soda reports `owner`, `lastActivity`, state, and
  `originAhead`, but it does not infer death or auto-reclaim. The integrator sees
  it via `sd sidequest list` and must decide to `refresh` + `finish` it, or
  `abandon` it. By design the reclaim *decision* is the driver's, not a soda
  timer — see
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
sd sidequest finish feat-parser -n   # preview + staleness
sd sidequest refresh feat-parser            # if origin moved; resolve inside if conflicted
sd sidequest finish feat-parser             # 2-parent local merge, prunes the sidequest
# ...repeat for feat-cli, feat-errors...

# Integrator publishes the converged base once.
sd sync                                      # pull-union + CAS fast-forward push
```

Each fold in a multi-agent flow carries its own authored description. A single
`-d` is accepted for one sidequest finish, but a batch finish refuses
a single shared description because one authored description cannot describe
several independent folds.

Nobody typed `git worktree`, `git merge`, `git rebase`, or `git push`.

---

## What is built vs outside soda

- ✅ **Shipped primitives:** sidequests (isolated worktree + stream + local-only
  lock), first-class conflicts, refresh-first fold-back with a CAS lease,
  divergence-union reconcile + CAS publish, DPK packs, JSON-only effect-tagged
  commands.
- ✅ **Verified concurrency safety:** all Soda state mutations serialize under
  the shared OS file-lock engine (`src/locks.rs`, `File::try_lock()` with
  per-resource lock scopes, fixed global acquisition order, sibling `.owner`
  metadata, and immediate OS release on process crash/kill with zero stale
  wait; plus `index.lock.soda-owner` dead-owner reclaim for Soda Git index
  transactions). Concurrent agents cannot corrupt shared state — this is the
  hard part and it is done.
- ✅ **Ready with explicit contention behavior:** fold-backs serialize correctly.
  Under a very busy swarm, a caller can see bounded-retry failure instead of FIFO
  queueing. That is a driver backoff concern, not a repo-corruption risk.
- ✅ **Shipped — sidequest owner:** a sidequest **`owner`** field is stored once at
  `start -O` and surfaced in `sd sidequest list` / `abandon -O`; soda
  never interprets it.
- ✅ **Shipped — derived liveness:** `sd sidequest list` derives `lastActivity` on
  read (stream tip time, journal-enriched); there is no heartbeat, timer, or
  expiry in soda, and reclamation remains driver-owned. See
  [Sidequest ownership and liveness](#sidequest-ownership-and-liveness).
- ✅ **Decided — no roles in soda:** capability enforcement lives *outside* soda —
  topology (built) + OS credential isolation (deployment) + `sd-mcp` allow-lists
  (guardrails). soda keeps enforcing only its structural invariants. See
  [Enforcement](#enforcement).
- ✅ **Intentionally outside soda — orchestration / assignment:** soda provides
  the safe multi-agent version-control primitives. It does not assign tasks,
  spawn workers, or schedule queues; that belongs to the harness or human running
  the agents.

---

## Current soda boundary

The multi-agent version-control layer is ready with the shipped sidequest
ownership and liveness behavior:

1. **Sidequest `owner`.** `sd sidequest start -O <id>` stores it once on the
   sidequest entry and reports it from `sd sidequest list`; soda stores and reports
   the id but never interprets it.
2. **Derived `lastActivity` in `sd sidequest list`.** A read-time projection from
   the sidequest stream tip's committer time, optionally enriched by the latest
   journal event `ts`. No new stored state, no heartbeat.
3. **`-O` scope on `sd sidequest list` / `abandon`.** So a driver can
   find and bulk-reclaim a dead agent's lines without introducing any soda timer
   or auto-expiry.

Everything else is **outside soda core**. The driver or harness owns task
assignment, worker process lifecycle, and the reclaim trigger.

## Decisions

Resolved for this model (see the sections above for the mechanics):

1. **Integrator model — single.** One integrator owns the base stream and the
   remote; fold-backs serialize on the target worktree and ref locks rather than
   a single repo-wide lock.
2. **Base-stream contention — bounded-retry-then-fail.** No FIFO queue in soda;
   retry/backoff belongs to the driver if a busy swarm shows finish contention.
3. **Reclamation — driver-triggered, no soda timer.** `owner` stored once at
   `start`; `lastActivity` derived on read; no heartbeat/expiry.
4. **Enforcement — no role system in soda.** The deployment wrapper owns its
   topology and credential isolation.
5. **Conflict ownership — worker resolves in its sidequest (refresh-first).** The
   integrator only resolves when it chooses to `refresh` / `finish` a line itself.

## Related docs

- [`AGENTIC.md`](./AGENTIC.md) — the single-agent loop this extends.
- [`SIDEQUEST.md`](./SIDEQUEST.md) — the isolation primitive (start/refresh/finish/abandon, leases, locks).
- [`CONFLICTS.md`](./CONFLICTS.md) — the conflict transaction contract every fold-back uses.
- [`STREAMS.md`](./STREAMS.md) — the stream model workers and the base share.
- [`SCENARIOS.md`](./SCENARIOS.md) — the core workflows this serves.
