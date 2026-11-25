# Rust-owned contract fixtures

All fixtures in this directory are consumed directly by native Rust unit and
integration tests. The former TypeScript oracle bundle and retired-oracle trees
have been removed from this repository.

| Location | Purpose | Active coverage |
| --- | --- | --- |
| `golden/` | Historical stdout/stderr scenario expectations | Executed by `tests/cases/golden_corpus.rs` |
| `cli-reference.json` | Frozen CLI contract responses | Consumed by `tests/support/cli_contract.rs` and the CLI contract tests |
| `native-cli-overrides.json` | Reviewed native CLI wording overrides | Consumed by `tests/support/native_cli.rs` |
| `runtime_state_interoperability.json` | Frozen `.sd/` status, opened, and logical-state snapshots | Consumed by `tests/cases/runtime_state.rs` |
| `status_file_types.json` | Expected native and opened `sd status` file-type projections | Consumed by `src/status.rs` and `tests/cases/runtime_state.rs` |
| `invalid_assign_failure.json` | Expected invalid `sd assign` failure envelope | Consumed by `tests/cases/runtime_state.rs` |
| `phase22-corpus.json` | Deterministic parser, archive, and selector replay corpus | Consumed by `tests/cases/phase22_fuzz_replay.rs` |
| `shared-core/` | Captured `sd diff` records for viewer and display tests | Consumed by `src/review_records.rs`, `tests/cases/review_display.rs`, and `windows-ui` |

## Frozen CLI reference

`cli-reference.json` records expected exit codes, stdout, and stderr for the
CLI arity, global, help, inventory, and schema contract tests.

Execution uses a fresh deterministic Git repository, initializes Soda, sets
isolated home paths, and configures repository-local author identity. The tests
execute only the native Rust `sd` binary and do not require Node or an external
TypeScript checkout.

Help is compared byte-for-byte. Other streams retain the JSON comparison
contract: exclude top-level `timingMs`, and exclude top-level `cliVersion` only
for schema responses. Only the known fixture repository and home paths are
replaced inside string values. Error text and envelope structure are not
excluded.

An intentional refresh is a reviewed change, not a test setup step:

```powershell
cargo xtask capture-cli-reference <reference-executable> --write
cargo test --test integration cli_arity_contract cli_global_contract cli_help_contract cli_inventory_contract cli_schema_contract
```

The capture tool is Rust-native. It records executable and explicit argument-file
hashes before and after capture. `--output <path>` captures separate review
evidence.

`native-cli-overrides.json` records reviewed native wording changes without
altering the frozen reference. Review changes to `cli-reference.json` carefully
before accepting a refresh, and never regenerate expectations to conceal a
regression. The golden corpus stays unchanged when the CLI reference is
refreshed.
