# Development, build, and CI

Soda is a native Rust workspace. Building and testing the core CLI requires a Rust toolchain and Git (no Node or npm). Editor and client extensions under `extensions/` have their own toolchains and tests.

## Prerequisites

- **Core CLI and native Windows viewer**: Rust toolchain (`cargo`, `rustc`, `rustfmt`, `clippy`) and Git.
- **Obsidian and VS Code extensions**: Node.js 26 and npm.

## Build, test, and install

From the repository root:

```bash
cargo build --release --locked
cargo test --workspace --locked
cargo xtask ci
```

`cargo xtask ci` is the authoritative native gate. It checks formatting (`rustfmt`), Clippy (`-D warnings`), command and schema catalog parity, repository-specific semantic lints (`tools/soda-lints`), and the full workspace test suite.

### Windows helper scripts

On Windows, batch helpers wrap the common Cargo commands from the repository root (or by full path from another directory):

- `build.cmd` builds the release binary at `target\release\sd.exe`.
- `test.cmd` runs `cargo test --workspace --locked` and forwards extra Cargo arguments.
- `build-install.cmd` (or `install.cmd`, which delegates to it) installs `sd.exe` for the current account via `cargo install --path . --locked --bin sd --force`.

Cargo installs `sd.exe` into `%USERPROFILE%\.cargo\bin` (or the configured Cargo install root's `bin` directory). Ensure that directory is on `PATH`.

### Self-updating with `sd update`

`sd update` locates the Soda source checkout from the running executable directory, the launch directory, or repository roots recorded in `~/.sd/sidequests.json`. It syncs the source checkout and runs `cargo install --path . --locked --bin sd --force`. On Windows, it releases the running executable's file lock first while keeping a runnable copy. Success reports `synced`, `built`, and `installed` as `true`.

## Native maintenance commands

```text
cargo xtask ci
cargo xtask check-catalogs
cargo xtask ditl --left <sd-binary> --right <sd-binary>
cargo install --path xtask --locked --bin soda-vcs-mode
```

- `cargo xtask check-catalogs` verifies parity between `src/schema_catalog.json` and `src/command_contract_catalog.json`.
- `cargo xtask ditl` runs differential day-in-the-life comparisons between two `sd` binaries.
- `soda-vcs-mode` builds the VCS mode detector binary used by companion skills.

## Extensions

Extensions live under `extensions/` and stay decoupled from the core Rust runtime:

| Extension | Path | Toolchain / Test |
| --- | --- | --- |
| Obsidian plugin | `extensions/obsidian` | Node 26 (`npm ci && npm run build && npm test`) |
| VS Code extension | `extensions/vscode` | Node 26 (`npm ci && npm run build && npm test`) |
| Copilot CLI hook | `extensions/copilot-cli` | PowerShell (`test/git-safety.smoke.ps1`) |
| Oh My Posh prompt | `extensions/oh-my-posh` | PowerShell (`sd-status.ps1`) |

See [`OBSIDIAN.md`](./OBSIDIAN.md) and each extension directory's `README.md` for architecture and install steps.

## Continuous integration

GitHub Actions (`.github/workflows/ci.yml`) runs on `windows-latest` and executes:

1. `cargo xtask ci` (formatting, Clippy, catalog parity, `soda-lints`, and full workspace tests including `soda-rs`, `soda-windows`, `soda-ui-contract`, `soda-lints`, and `xtask`).
2. `extensions/obsidian` build and test on Node 26.
3. `extensions/vscode` build and test on Node 26.

See [`LINT-POLICY.md`](./LINT-POLICY.md) for lint gates and [`PRINCIPLES.md`](./PRINCIPLES.md) for engineering standards.

## Project structure

```text
Cargo.toml               # Native Rust workspace and shared Cargo.lock
src/
  main.rs                # sd executable entry point
  lib.rs                 # Command dispatch and runtime funnel
  *.rs                   # Commands, Git engine, workspace, journal, and catalogs
tests/                   # Rust integration, golden, and contract tests
ui-contract/             # Shared UI contract crate for native diff views
windows/                 # Native Windows visual diff viewer (soda-windows)
windows-ui/              # Native Windows UI assets, components, and tests
tools/soda-lints/        # Repository-specific Rust semantic and structural lints
xtask/                   # Rust CI runner, catalog checks, DITL, and soda-vcs-mode
bench/                   # Native Rust performance benchmarks
fixtures/                # Shared test fixtures
docs/                    # Architecture, workflow, and contract documentation
extensions/
  copilot-cli/           # Copilot CLI preToolUse / preMcpToolCall raw-Git guard
  obsidian/              # Windows desktop Obsidian vault sync plugin
  oh-my-posh/            # Stream-first prompt integration
  vscode/                # VS Code extension
```
