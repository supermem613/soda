# Recovered contract evidence

`recovery-manifest.json` maps the historical evidence recovered from commit
`c0fa360d4e3289e3736032a00f03f4203b23bfa4` to its Rust-owned location. Each entry
records its original path, byte count, SHA-256, and recovery disposition.

| Location | Purpose | Active coverage |
| --- | --- | --- |
| `golden/` | All 73 historical stdout/stderr files, unchanged | Scenario execution still needs a Rust port |
| `retired-oracle/cli_*_contract.rs` | Original five CLI contract tests | Replaced by the five top-level CLI contract tests |
| `retired-oracle/support/` | Original TypeScript differential helper | Preserved for inspection, not compiled |
| `retired-oracle/runtime_state_differential.rs` | Original four cross-runtime state scenarios | Replacement remains pending |
| `retired-oracle/fixtures/` | Original runtime cases and obsolete bundle manifest | Historical evidence, not the current reference |
| `cli-reference.json` | Approved current TypeScript CLI responses and bundle hashes | Consumed by the Rust-only CLI contract tests |

The original TypeScript golden runner and scenario catalog are retained only in
the recovery session artifacts. No TypeScript runner is restored to this repo.
Preserving a file does not restore its behavioral coverage.

## Frozen CLI reference

Marcus Markiewicz approved replacing the obsolete reference with the current
external TypeScript checkout on October 5, 2026. The capture records the Node
version, CLI version, complete JavaScript bundle inventory, and every expected
exit code, stdout, and stderr. Bundle hashes must remain unchanged throughout
capture.

Both capture and Rust execution use a fresh deterministic Git repository,
initialize Soda, set separate home paths, and configure repository-local author
identity. Git CLI configuration paths are isolated through its standard process
environment. Native libgit2 can still read platform-global Git configuration, so
the Rust fixtures do not depend on those environment overrides to mask inherited
identity. The tests execute only the Rust binary. They do not need Node, the
external TypeScript checkout, or a reference bundle.

Help is compared byte-for-byte. Other streams retain the original JSON
comparison contract: exclude top-level `timingMs`, and exclude top-level
`cliVersion` only for schema responses. Only the known fixture repository and
home paths are replaced inside string values. Error text and envelope structure
are not excluded.

An intentional refresh is a reviewed change, not a test setup step:

```powershell
cargo xtask capture-cli-reference <external-reference-executable> --write
cargo test --test cli_arity_contract --test cli_global_contract --test cli_help_contract --test cli_inventory_contract --test cli_schema_contract
```

The capture tool is Rust-native. It records executable and explicit argument-file
hashes before and after capture. `--reference-arg <arg>` supports an explicitly
selected external oracle launcher, and `--output <path>` captures separate review
evidence. Never use the implementation under test as its own oracle.

`native-cli-overrides.json` records reviewed native-only wording changes without
altering the historical reference. The Rust-native self-update migration changes
only the update descriptions. Doctor accepts its documented optional `fix`
input, so its help declares `[fix]` and unknown inputs return the handler's usage
error instead of the incorrect zero-argument error. Other reference comparisons
retain their reviewed expectations. Merge help includes the existing `ancestry`
subcommand without rewriting the historical TypeScript reference.
The existing merge ancestry command is now exposed in the native full schema
and summary without changing the historical capture.

Review changes to both the reference responses and its bundle inventory before
accepting a refresh. Do not regenerate expectations to conceal a Rust failure.
The historical golden corpus stays unchanged when the CLI reference is refreshed.
