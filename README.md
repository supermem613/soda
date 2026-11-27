# soda

Ordinary Git workflows break down under agentic development because a single staging index, local branch ceremony, and destructive conflict rebases fight long sequences of small, revisable edits. `soda` replaces that daily loop with one CLI (`sd`) built around chunk-level changelists, stream-first work, disposable sidequests, structured conflicts, and JSON-only output, while keeping the working tree a plain Git repository that works with `git`, VS Code, and every existing remote host.

Everything `soda` tracks outside Git lives in one gitignored `.sd/` directory next to `.git`, guarded by repo-local managed hooks that redirect raw `git commit` and `git push` calls back to `sd submit` and `sd push`. Running `sd uninit` removes those hooks and `.sd/` cleanly when a checkout needs to return to plain Git.

## Core capabilities

- **Chunk-level changelists.** A single modified file can belong to multiple named, stackable changelists at the same time. Edits auto-discover into the `default` changelist, and `sd chunk` assigns line ranges with content-anchored ownership that survives line shifts ([`docs/SCENARIOS.md`](./docs/SCENARIOS.md)).
- **Streams and disposable sidequests.** Every worktree stays on a stream (`default` for the attached Git branch, or detached named streams that never pollute local Git branches). Isolated work runs in disposable sidequest worktrees, and Windows ReFS volumes (including Dev Drives) clone clean donor files with automatic block cloning ([`docs/STREAMS.md`](./docs/STREAMS.md), [`docs/SIDEQUEST.md`](./docs/SIDEQUEST.md)).
- **First-class conflicts and local recovery.** Stream pulls rebase onto an updated base and record conflicts as structured data rather than aborting into a broken repository state. Even further, every local mutation writes journal and undo evidence so operations stay inspectable and reversible ([`docs/CONFLICTS.md`](./docs/CONFLICTS.md), [`docs/JOURNAL.md`](./docs/JOURNAL.md)).
- **JSON-only contract.** Every command emits `{ ok, command, data }` on success or `{ ok, command, error, hint }` on failure, while `sd schema` exposes the full machine-readable catalog of all 54 top-level commands and 83 command paths ([`docs/OUTPUT.md`](./docs/OUTPUT.md), [`docs/COMMANDS.md`](./docs/COMMANDS.md)).
- **Portable packs and native review.** `sd pack` exports changelists, captured diffs, or sidequest deltas into portable `.dpk` archives that replay or rewind without rewriting Git history, and `sd vdiff` opens changes in a native Windows viewer ([`docs/PACK-FORMAT.md`](./docs/PACK-FORMAT.md), [`docs/NATIVE-VDIFF.md`](./docs/NATIVE-VDIFF.md)).

## Quick start

Building and installing `sd` requires a Rust toolchain and Git (no Node or npm for the core CLI).

```bash
git clone https://github.com/supermem613/soda.git
cd soda
cargo install --path . --locked --bin sd
```

On Windows, running `install.cmd` (or `build-install.cmd`) from the repository root builds and installs `sd.exe` into Cargo's `bin` directory with `--force`. Subsequent updates run directly through `sd update`.

Adopt any existing Git repository once with `sd init` (both `sd clone` and `sd connect` adopt automatically), then drive the daily loop through `sd`:

```bash
cd my-git-project
sd init
# Edit files normally. Soda discovers changes into the default changelist.
sd opened
sd submit -d "tighten auth check"
sd history
```

In order to split two unrelated edits inside one file into separate changelists before submitting:

```bash
sd chunks src/auth.rs
sd chunk -c fix-auth src/auth.rs:10-14
sd chunk -c refactor src/auth.rs:40-58
sd submit -c fix-auth -d "tighten auth check"
```

In practice, coding agents get the highest safety by packing each step outside the repository before landing one clean commit at the end (see [`docs/AGENTIC.md`](./docs/AGENTIC.md) for cross-machine replay and shared-branch reconciliation):

```bash
sd pack default -o ../steps/01-first-step.dpk
# Continue iterating, or rewind to an earlier pack at any time:
sd revert -a
sd apply -f ../steps/01-first-step.dpk
sd submit -d "complete feature"
```

It is worth noting that `sd status` is the sole command that runs on an unadopted repository without error (it returns a read-only Git snapshot marked `"initialized": false` and writes nothing to disk).

## Extensions and integrations

Client integrations stay decoupled from the core Rust binary and communicate over the `sd` JSON contract:

- **Obsidian** ([`extensions/obsidian`](./extensions/obsidian/)). Windows desktop vault client with serialized `status`, `submit`, and `sync` automation (see [`docs/OBSIDIAN.md`](./docs/OBSIDIAN.md)).
- **VS Code** ([`extensions/vscode`](./extensions/vscode/)). Editor integration built on Node 26.
- **Copilot CLI** ([`extensions/copilot-cli`](./extensions/copilot-cli/)). `preToolUse` and `preMcpToolCall` guard hook that denies raw mutating Git calls inside Soda-managed repositories.
- **Oh My Posh** ([`extensions/oh-my-posh`](./extensions/oh-my-posh/)). Stream-first shell prompt integration powered by `sd status`.

## Documentation

Every detailed specification, workflow guide, and engineering contract lives under [`docs/`](./docs/).

### Workflows and CLI

| Document | Scope |
| --- | --- |
| [`docs/COMMANDS.md`](./docs/COMMANDS.md) | Complete reference for all 54 top-level commands, 83 command paths, and path-selector rules. |
| [`docs/SCENARIOS.md`](./docs/SCENARIOS.md) | End-to-end changelist, reconciliation, and stream workflows with global invariants. |
| [`docs/AGENTIC.md`](./docs/AGENTIC.md) | Pack-per-step agent workflow, rewind loops, and cross-machine replay. |
| [`docs/MULTI-AGENT.md`](./docs/MULTI-AGENT.md) | Running multiple concurrent agents safely against one repository. |
| [`docs/STREAMS.md`](./docs/STREAMS.md) | Stream-first development model, `default` vs named streams, and remote bindings. |
| [`docs/SIDEQUEST.md`](./docs/SIDEQUEST.md) | Disposable worktrees, PR-backed sidequests, fold lifecycles, and Windows ReFS block cloning. |
| [`docs/CONFLICTS.md`](./docs/CONFLICTS.md) | Carried conflicts, side roles, `resolve` / `continue` / `abort` flows, and troubleshooting. |
| [`docs/GIT-COVERAGE.md`](./docs/GIT-COVERAGE.md) | Mapping from Git commands to `sd` equivalents and supported raw-Git boundaries. |

### Contracts, state, and formats

| Document | Scope |
| --- | --- |
| [`docs/OUTPUT.md`](./docs/OUTPUT.md) | JSON envelope contract and `data`-shape law enforced on every command. |
| [`docs/DIFF.md`](./docs/DIFF.md) | Structured lossless change-bundle specification and chunk diff model. |
| [`docs/PACK-FORMAT.md`](./docs/PACK-FORMAT.md) | Portable `.dpk` archive layout, sequencing, and reconstruction rules. |
| [`docs/WORKSPACE.md`](./docs/WORKSPACE.md) | `.sd/` directory layout, single-entry adoption, doctor boundaries, and HEAD drift reconciliation. |
| [`docs/CONFIG.md`](./docs/CONFIG.md) | Profile, workspace, and repo-default configuration keys, precedence, and push/commit blocks. |
| [`docs/JOURNAL.md`](./docs/JOURNAL.md) | Local operation journal, undo/redo snapshots, and explicit recovery artifacts. |
| [`docs/GIT-INTERLOCK.md`](./docs/GIT-INTERLOCK.md) | Managed raw-Git guard hooks, lifecycle hook forwarding (`post-merge`, `post-checkout`), and `sd uninit`. |
| [`docs/REPO-IDENTITY.md`](./docs/REPO-IDENTITY.md) | Per-clone UUID identity (`.sd/repo-id`) and workspace filesystem parity invariants. |

### Native viewer and extensions

| Document | Scope |
| --- | --- |
| [`docs/NATIVE-VDIFF.md`](./docs/NATIVE-VDIFF.md) | Native Windows visual diff viewer boundary, architecture, and runtime requirements. |
| [`docs/OBSIDIAN.md`](./docs/OBSIDIAN.md) | Soda for Obsidian architecture, commands, settings, and automatic sync scheduling. |

### Engineering and operations

| Document | Scope |
| --- | --- |
| [`docs/PRINCIPLES.md`](./docs/PRINCIPLES.md) | Normative engineering charter governing every change to `soda`. |
| [`docs/DEVELOPMENT.md`](./docs/DEVELOPMENT.md) | Build, test, `cargo xtask ci`, Windows scripts, extension toolchains, CI, and repository layout. |
| [`docs/LINT-POLICY.md`](./docs/LINT-POLICY.md) | Rust formatting, Clippy, semantic lints (`tools/soda-lints`), and structural rules. |
| [`docs/PERFORMANCE.md`](./docs/PERFORMANCE.md) | Measurement-first limit policy, `-z` / `sd dev perf` trace capture, and reconciliation fast paths. |
| [`docs/REPLACEMENT-CONTRACT.md`](./docs/REPLACEMENT-CONTRACT.md) | Native Rust runtime invariants, process boundaries, and CLI compatibility guarantees. |
| [`docs/REVIEW-CORE.md`](./docs/REVIEW-CORE.md) | Historical architecture note for the retired renderer-neutral review seam. |

## License and security

`soda` is released under the [MIT License](./LICENSE). See [`SECURITY.md`](./SECURITY.md) for vulnerability reporting guidance.
