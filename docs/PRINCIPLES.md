# Core principles

These are the principles every change to soda must follow. They are **normative**:
a change that violates one is a bug, not a style preference. They sit above any
single feature — when a principle and a convenience collide, the principle wins.

Two companion documents carry the *product* laws and the *merge* design; this
document is the contributor-facing engineering charter that applies to **every**
change:

- [`SCENARIOS.md`](./SCENARIOS.md) — the four core scenarios and their global
  invariants (the product north star).
- [`MERGE.md`](./MERGE.md) — the conflict/merge design pillars.
- [`OUTPUT.md`](./OUTPUT.md) — the JSON envelope and `data`-shape law every
  command's output must follow.

---

## Product

0. **Agentic First.** soda is meant to be driven by agents. It can be used by humans, but the design is optimized for agents that can read and write JSON. Every command, contract, and data shape is designed to be machine-readable and machine-usable producing JSON.

1. **Chunks are the minimum unit of operation.** A changelist owns changed lines at **chunk** granularity, so the changed lines of a single dirty file can belong to several changelists at once. Every command, contract, and data  shape treats the chunk — not the file — as the smallest thing soda operates on. Ownership is content-anchored so it survives line shifts, and the union of every changelist's chunks for a file reconstructs the working-tree bytes exactly. A new surface that can only act on whole files is incomplete.

2. **Reads never mutate.** `sd diff`, `sd chunks`, `sd opened`, `sd history`, `sd journal`, and `sd status` are side-effect free. An inspect command that changes workspace state is a bug.

3. **The worktree stays a valid git repo.** git sees consistent bytes at all times. soda adds exactly one ignored `.sd/` directory and writes no commits, trailers, or hooks of its own. Run `git` against the repo and it behaves exactly as it always has.

## Architecture

5. **One engine, one funnel per concern.** Each mutation has a single writer and every surface routes through it. For example, `applyResolution` is the only path that clears a carried conflict and records the resolution cache; CLI, visual diff, mergetool, and AI surfaces all funnel through it. No second writer for the same concern.

6. **Registry is the source of truth.** `src/registry.ts` drives `sd schema`, docs, help examples, and generated skill prompts. They stay in parity — never  edit one in isolation and let the others drift.

7. **Every command is in the local journal.** New or changed commands route through the `runCommand` funnel and add a coverage sample, or carry a documented exemption in the journal capture contract. Undo/redo coverage is a separate explicit classification: the authoritative manifest is `test/fixtures/undoRedoCoverage.ts`, and the guard is `test/unit/undo-redo-coverage.test.ts`. Commands are classified as `cycle-covered`, `read-preserves-redo`, `explicit-exception`, or `exempt`, and every explicit exception names the workflow it skips (network reconciliation/publish, bootstrap repo creation/connection, sidequest orchestration, merge-conflict state transitions, recovery tooling, configuration edits, or artifact pack/apply workflows) instead of using a blanket "outside coverage" reason. Keep [`JOURNAL.md`](./JOURNAL.md) and the journal-coverage tests green.

8. **Recovery is journal evidence plus explicit state.** The journal records the
   forensic timeline and compact recovery pointers. It is not the sole backup.
   Recoverable soda state must have an explicit artifact (`sd recovery export`,
   DPK provenance, shelves, carry journals, conflict records) that can be
   validated and restored. Undo and redo are current local snapshot recovery for
   captured local sd operations. That layer is recovery data for the current
   workspace, not remote backup. It cannot recover missing git objects, cannot
   undo external non-sd edits made after an operation, does not use
   `outputPreview` as state, and does not make stack-management or read-only
   commands themselves undoable operations. Do not parse `outputPreview` to
   rebuild state.

9. **State schemas never coexist silently.** Durable soda state has exactly one
   current schema at a time. Normal commands must fail loudly on legacy, future,
   or mixed-format state and point at the explicit doctor repair command. Only
   `sd doctor ... --fix` may migrate old state or remove obsolete schema markers.

## Engineering discipline

10. **TDD before fixes.** Reproduce a bug with a failing test before touching product code, verify the failure mode, then fix and confirm the test flips to  green. No fix lands without a test that would have caught the bug.

11. **No env-var reads in product code; lean deps.** `process.env` reads are  restricted to subprocess spawn options (e.g. `GIT_INDEX_FILE` for git plumbing). Use explicit config files, CLI args, or constructor params for everything else. Adding a runtime dependency needs a clear, stated reason.

12. **Cross-platform always.** CI runs on Ubuntu and Windows. No path separator, line-ending, or platform assumptions; code and tests pass on both.

---

## Target principles (not yet fully realized)

These are principles we are committing to but have **not** finished building.
They are listed here so new work moves toward them rather than away.

- **Undo and redo are current local snapshot recovery.** The current surface
  uses `sd restore` and `sd revert` for path-level and submitted-change rewinds,
  and it also supports local snapshot recovery for captured local sd operations.
  The journal stays forensic evidence; recoverable state needs an explicit artifact.
  New local mutations should be designed with that end state in mind.
