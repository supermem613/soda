# Core principles

These are the principles every change to soda must follow. They are **normative**:
a change that violates one is a bug, not a style preference. They sit above any
single feature — when a principle and a convenience collide, the principle wins.

Companion documents describe the durable command workflows and output contract.
This document is the contributor-facing engineering charter that applies to
**every** change:

- [`SCENARIOS.md`](./SCENARIOS.md) — the core workflows and their global
  invariants.
- [`CONFLICTS.md`](./CONFLICTS.md) — the conflict-resolution contract.
- [`OUTPUT.md`](./OUTPUT.md) — the JSON envelope and `data`-shape law every
  command's output must follow.

---

## Product

0. **Agentic First.** soda is meant to be driven by agents. It can be used by humans, but the design is optimized for agents that can read and write JSON. Every command, contract, and data shape is designed to be machine-readable and machine-usable producing JSON.

1. **Chunks are the minimum unit of operation.** A changelist owns persisted change regions, so one dirty file can belong to several changelists. A display hunk is not an ownership boundary. Owners survive line shifts and unambiguous re-edits. Ambiguity retains prior claims and evidence rather than assigning them to `default`. The full union reconstructs exact working-tree bytes even when attribution is unresolved. Scoped writes require proven ownership. A new surface that can only act on whole files is incomplete.

2. **Reads never mutate.** `sd diff`, `sd chunks`, `sd opened`, `sd history`, `sd journal`, and `sd status` are side-effect free. An inspect command that changes workspace state is a bug.

3. **The worktree stays a valid git repo.** git sees consistent bytes at all times. soda adds one ignored `.sd/` directory and manages local hooks that direct raw commits and pushes to the corresponding `sd` commands. Run other git workflows against the repo normally.

## Architecture

5. **One engine, one funnel per concern.** Each mutation has a single writer and every surface routes through it. For example, `applyResolution` is the only path that clears a carried conflict and records the resolution cache; CLI, visual diff, mergetool, and AI surfaces all funnel through it. No second writer for the same concern.

6. **Registry is the source of truth.** `src/registry.ts` drives `sd schema`, docs, help examples, and generated skill prompts. They stay in parity — never  edit one in isolation and let the others drift.

7. **Every command is in the local journal.** New or changed commands route through the `runCommand` funnel and add a coverage sample, or carry a documented exemption in the journal capture contract. Undo/redo coverage is a separate explicit classification: the authoritative manifest is `test/fixtures/undoRedoCoverage.ts`, and the guard is `test/unit/undo-redo-coverage.test.ts`. Commands are classified as `cycle-covered`, `read-preserves-redo`, `explicit-exception`, or `exempt`. A `cycle-covered` command must reference a test that proves a full undo then redo round-trip restores and then re-applies its state. Every `explicit-exception` entry must declare a typed `workflow` from the closed allowlist in `src/journal/undoRedoExemptionWorkflows.ts`, and that workflow must list the command: network reconciliation/publish, bootstrap repo creation/connection/teardown, sidequest orchestration, merge-conflict state transitions, recovery tooling, configuration edits, artifact pack/apply (`.dpk`) workflows, reference-tag mutations, or client self-update. The reason string is documentation only and grants no exemption authority, so a local mutation cannot self-exempt by wording. Keep [`JOURNAL.md`](./JOURNAL.md) and the journal-coverage tests green.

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
   current write schema at a time. Normal commands read legacy pending versions
   1 and 2 as current state with all changes in `default`. Compatibility decoding
   does not rewrite the store. Ordinary mutations and undo snapshots persist the current schema.
   Future, invalid, and mixed-format current state must fail loudly. Other legacy
   stores and retired schema markers require explicit `sd doctor ... fix`.

## Engineering discipline

10. **TDD before fixes.** Reproduce a bug with a failing test before touching product code, verify the failure mode, then fix and confirm the test flips to  green. No fix lands without a test that would have caught the bug.

11. **No env-var reads in product code; lean deps.** `process.env` reads are  restricted to subprocess spawn options (e.g. `GIT_INDEX_FILE` for git plumbing). Use explicit config files, CLI args, or constructor params for everything else. Adding a runtime dependency needs a clear, stated reason.

12. **Cross-platform always.** CI runs on Ubuntu and Windows. No path separator, line-ending, or platform assumptions; code and tests pass on both.

---
