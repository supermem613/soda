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

1. **Chunks are the minimum unit of operation.** A changelist owns changed lines at **chunk** granularity, so the changed lines of a single dirty file can belong to several changelists at once. Every command, contract, and data  shape treats the chunk — not the file — as the smallest thing soda operates on. Ownership is content-anchored so it survives line shifts, and the union of every changelist's chunks for a file reconstructs the working-tree bytes exactly. A new surface that can only act on whole files is incomplete.

2. **Reads never mutate.** `sd diff`, `sd chunks`, `sd opened`, `sd history`, `sd journal`, and `sd status` are side-effect free. An inspect command that changes workspace state is a bug.

3. **The worktree stays a valid git repo.** git sees consistent bytes at all times. soda adds one ignored `.sd/` directory and manages local hooks that direct raw commits and pushes to the corresponding `sd` commands. Run other git workflows against the repo normally.

   **Publish only on request.** soda pushes only when the command that the user typed asks for a push: `sd push`, `sd sync`, `sd submit -p`, and `sd repair -p`. No command pushes as a side effect of finishing other work. In particular, finishing a conflict never pushes, because nobody has checked that result yet. The result says that it is not published and names the next command.

## Architecture

4. **One engine, one funnel per concern.** Each mutation has a single writer and every surface routes through it. For example, conflict resolution funnels through one shared writer that clears carried conflicts and records the resolution cache across CLI, visual diff, and agent surfaces. No second writer for the same concern.

5. **Catalogs are the source of truth.** The Rust command-contract and schema
catalogs drive `sd schema`, docs, help examples, and generated integrations.
They stay in parity. Never edit one surface in isolation and let the others
drift.

6. **Every command is in the local journal.** New or changed commands route
through the Rust runtime funnel and add focused journal and undo/redo coverage,
or carry a documented exemption in the journal capture contract. An exemption
is a closed, typed workflow classification. A reason string alone grants no
authority. Keep [`JOURNAL.md`](./JOURNAL.md) and the Rust journal tests green.

7. **Recovery is journal evidence plus explicit state.** The journal records the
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

8. **State schemas never coexist silently.** Durable soda state has exactly one
   current schema at a time. Normal commands must fail loudly on legacy, future,
   or mixed-format state and point at the explicit doctor repair command. Only
   `sd doctor ... fix` may migrate old state or remove retired schema markers.

## Engineering discipline

9. **TDD before fixes.** Reproduce a bug with a failing test before touching product code, verify the failure mode, then fix and confirm the test flips to green. No fix lands without a test that would have caught the bug.

10. **No new env-var configuration; lean deps.** Use explicit config files,
CLI args, or constructor parameters for product configuration. Standard
platform process contracts are narrow exceptions. Adding a runtime dependency
needs a clear, stated reason.

11. **Cross-platform engineering.** Avoid path-separator, line-ending, or
hardcoded platform assumptions in core Rust code and tests. GitHub Actions CI
runs on both Windows (`windows-latest`) and Linux (`ubuntu-latest`) in
`.github/workflows/ci.yml`, keeping Unix and Windows compatibility verified on
every change.

12. **Single-letter `-<letter>` switches only.** Public `sd` CLI switches must
be single-letter `-<letter>` flags (`^-[A-Za-z0-9]$`), including the leading
global `-g <key>=<value>` ephemeral config override (for example
`-g profile.home=<dir>`). Never introduce `--long` or multi-letter `-word`
switches, in public commands or in private worker processes. There are no
exceptions. `--` alone is the end-of-options separator, not a switch. The
`soda/single-letter-switches` law enforces this, and
`soda/capture-flag-reserved` keeps `-z` for performance capture only.
`soda/no-global-switch-reuse` stops a command from giving `-g`, `-h`, `-V`, or
`-z` a second meaning, and `soda/shared-switch-meaning` gives `-n`, `-m`, `-d`,
`-c`, `-0`, `-E`, `-B`, `-f`, `-T`, `-k`, `-o`, `-a`, `-b`, `-r`, `-R`, and `-M`
one meaning on every command. A switch that chooses rebase or merge is always
`-M`. One check before every parser refuses a switch that
the catalog does not publish. `cargo xtask lint` requires the schema, the
contract catalog, the help text, and each `sd` example in the docs to agree.

---
