# AGENTS.md

Follow this path for every change in Soda. Machine-enforced rules live in code (`.lawgiver/laws/`, `tools/soda-lints/`, `xtask/`, `tests/`), not prose.

## What Done Looks Like

1. **VCS discipline**: Use `sd` for all version control (`sd status`, `sd assign -c <cl> <files...>`, `sd chunk -c <cl> <file>:<start>-<end>`). Never run raw `git` or add `Co-authored-by`.
2. **Golden proofs green**: Any change touching a golden path passes its formal oracle spec, seeded E2E test, and boundary fuzz suite. Any change touching `core_paths` passes the full suite.
3. **Drift lock clean**: Any edit to a path's `drift_watch_files` must update its corresponding spec module in the same change set so `check-golden-paths` passes.
4. **Gates green**: `cargo xtask lint` passes before `sd submit`; `cargo ci-main` passes before pushing `main`. When `extensions/` changes, also run its suites (`extensions/obsidian`, `extensions/vscode`, `extensions/copilot-cli`).

## Path To Follow (Commands)

```text
# 1. Inspect workspace and discover exact CLI contracts
sd status
sd schema -s

# 2. Fast inner loop: run only golden specs/E2E/fuzz affected by your diff (core edits run all)
cargo xtask test-affected
cargo xtask test-affected --dry-run

# 3. Verify registry, drift lock, and protected guard files
cargo xtask check-golden-paths --protect-guards

# 4. Run all golden tests or a single oracle, E2E, or fuzz filter directly
cargo test --test integration golden_
cargo test --test integration golden_specs_p1_p4::p1_
cargo test --test integration golden_e2e_and_fuzz::p1_

# 5. Static gate (fmt, Clippy -Dwarnings, catalogs, test targets, Lawgiver laws, soda-lints)
cargo fmt --all
cargo xtask lint

# 6. Main pre-push gate (after the final submit; checks outgoing commits, then runs full local CI)
sd pull -e
cargo ci-main
```

Windows lock note: if `rust-analyzer` holds `target/` (`LNK1104`), set a temporary `CARGO_TARGET_DIR` outside the repo and delete it afterward.

## Golden Path Registry

Canonical machine-readable registry: `golden_paths.json` (`core_paths`, `guard_paths`, and `paths` P1–P8 covering all 85 commands).

| Path | Flow | Primary Entry Points | Spec / E2E / Fuzz |
| --- | --- | --- | --- |
| **P1** | Adoption, lifecycle, status, doctor, repair, clean, update | `src/lib.rs`, `src/cli/mod.rs`, `src/state/workspace.rs` | `golden_specs_p1_p4::p1_`, `golden_e2e_and_fuzz::p1_` |
| **P2** | Changelists, pending worktree mutation, submit/unsubmit, undo/redo | `src/cli/dispatch.rs`, `src/ops/lifecycle.rs`, `src/state/chunks.rs` | `golden_specs_p1_p4::p2_`, `golden_e2e_and_fuzz::p2_` |
| **P3** | Read-only inspection, diffs, history, file reads, review viewers | `src/inspect/mod.rs`, `src/review/mod.rs`, `src/state/chunks.rs` | `golden_specs_p1_p4::p3_`, `golden_e2e_and_fuzz::p3_` |
| **P4** | Conflicts, merge transactions, resolve, continue/abort, rewind | `src/ops/merge.rs`, `src/workflows/resolve/mod.rs`, `src/state/conflicts.rs` | `golden_specs_p1_p4::p4_`, `golden_e2e_and_fuzz::p4_` |
| **P5** | Streams, remote bindings, pull/push/sync | `src/ops/stream.rs`, `src/workflows/remote_sync/mod.rs`, `src/git/git_engine/remotes.rs` | `golden_specs_p5_p8::p5::`, `golden_e2e_and_fuzz::p5_` |
| **P6** | Packs (`.dpk`), shelves, labels, portable replay | `src/pack/dpk.rs`, `src/pack/shelf.rs`, `src/ops/shelf_restore.rs` | `golden_specs_p5_p8::p6::`, `golden_e2e_and_fuzz::p6_` |
| **P7** | Journal, recovery, hooks, interlock, diagnostic reports | `src/core/journal.rs`, `src/guard/hooks.rs`, `src/maintenance/report.rs` | `golden_specs_p5_p8::p7::`, `golden_e2e_and_fuzz::p7_` |
| **P8** | Schema, help, config, sidequests, developer diagnostics | `src/core/help.rs`, `src/core/schema.rs`, `src/core/config/mod.rs`, `src/workflows/sidequest_start.rs` | `golden_specs_p5_p8::p8::`, `golden_e2e_and_fuzz::p8_` |

## Executable Laws (Self-Documenting Code)

There are no separate ADR prose files. Every architectural law is executable and self-documenting in code:

- **Single owners & unskippable contract/AST/CI guards**: `.lawgiver/laws/golden-guards.dl` (`soda/no-lint-suppression`, `soda/no-ignored-tests`, `soda/single-owner-pending-write`, `soda/single-owner-streams-schema`, `soda/single-owner-config-write`, `soda/single-owner-conflict-write`, `soda/golden-registry-valid`, `soda/no-ci-bypass`), `.lawgiver/laws/contracts.dl` (including `soda/single-letter-switches`, `soda/capture-flag-reserved`, `soda/no-global-switch-reuse`, `soda/shared-switch-meaning`, `soda/push-only-on-request`, and `soda/conflict-side-names`), `.lawgiver/laws/style-and-structure.dl`, `tools/soda-lints/src/main.rs`, `tools/soda-lints/src/test_sleep.rs`, `xtask/src/golden.rs`, `xtask/src/main.rs`, `.github/workflows/ci.yml`.
- **Formal state-machine specs & calibration proofs**:
  - Zero-dependency oracle harness (bounded BFS, deterministic shrinker, calibration runner): `tests/support/oracle.rs`, `tests/cases/golden_oracle_harness.rs`.
  - Path laws, independent reference models, must-fail broken configs, and real `sd` write-trace checks: `tests/cases/golden_specs_p1_p4.rs`, `tests/cases/golden_specs_p5_p8.rs`.
- **Seeded E2E & input-boundary fuzz suites**: `tests/cases/golden_e2e_and_fuzz.rs`.
- **Selective execution & drift lock**: `golden_paths.json` + `xtask/src/golden.rs` (`test-affected`, `check-golden-paths`).
- **Additional human context**: `docs/PRINCIPLES.md`, `docs/SCENARIOS.md`, `docs/LINT-POLICY.md`.
