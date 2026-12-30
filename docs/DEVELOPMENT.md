# Development, build, and CI

Soda is a native Rust workspace. Building and testing the core CLI requires a Rust toolchain and Git (no Node or npm). Editor and client extensions under `extensions/` have their own toolchains and tests.

## Prerequisites

- **Core CLI and native Windows viewer**: Rust toolchain (`cargo`, `rustc`, `rustfmt`, `clippy`) and Git.
- **Obsidian and VS Code extensions**: Node.js 26 and npm.

### Windows prerequisites

For the Rust MSVC toolchain, install Visual Studio or Visual Studio Build Tools with **Desktop development with C++**, including the MSVC build tools and a Windows SDK. VS Code alone does not provide these tools. If Visual Studio is already installed, add the workload using Visual Studio Installer's **Modify** action.

For a new Build Tools installation, you can use winget:

```powershell
winget install --id Microsoft.VisualStudio.2022.BuildTools -e --source winget --override "--wait --passive --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"
```

For an ARM64 Rust target, also select the ARM64 MSVC build tools in Visual Studio Installer. After installation, open a new terminal and rerun `cargo install --path . --locked --bin sd --force`. A `link.exe not found` error indicates that the MSVC linker is missing or not discoverable.

## Build, test, and install

From the repository root:

```bash
cargo build --release --locked
cargo test --workspace --locked
cargo xtask lint
cargo xtask ci
```

`cargo xtask lint` runs the fast static CI prefix (`check-test-targets`, `check-catalogs`, `rustfmt`, Clippy `-D warnings`, and all `tools/soda-lints` profiles) without executing the full test suite. Run it before every `sd submit`. `cargo xtask ci` is the authoritative native gate that adds the full workspace test suite on top of `cargo xtask lint`.

After the final submit and before pushing to `main`, run `sd pull -e` from the stream bound to `origin/main`, then run `cargo ci-main`. It checks protected files and spec drift from `origin/main` to `HEAD` before it runs `cargo xtask ci`. A worktree-only check cannot see already-submitted changes. To replay a previous push at its tip, pass the old tip as `cargo ci-main <base>`.

### Local pre-commit hook guard

`sd submit` executes `.git/hooks/pre-commit` when present. To block unformatted Rust changes automatically before every commit, write an executable `.git/hooks/pre-commit` script:

```sh
#!/bin/sh
if ! cargo fmt --all -- --check; then
  echo "pre-commit: Rust formatting failed. Run 'cargo fmt --all' and 'cargo xtask lint' before submitting." >&2
  exit 1
fi
```

### Install from source

From the repository root:

```bash
cargo install --path . --locked --bin sd --force
```

Cargo installs `sd.exe` into `%USERPROFILE%\.cargo\bin` (or the configured Cargo install root's `bin` directory). Ensure that directory is on `PATH`.

### Self-updating with `sd update`

`sd update` never probes the current working directory. It locates the Soda source checkout in this order:

1. Profile config `update.sourceRoot` in `~/.sd/config.json` (`sd config set -p update.sourceRoot <path>`). If configured but invalid, `sd update` fails loudly instead of falling back.
2. The build checkout path embedded into local `sd` binaries at compile time (omitted on CI builds and skipped cleanly if moved or deleted).
3. The running executable directory (for example `target/release/sd.exe` inside a checkout).

If none of these resolves a valid `soda-rs` checkout, `sd update` fails and points to `sd config set -p update.sourceRoot <path>`. It syncs the source checkout and verifies the checkout root and `soda-rs` package identity again.

When you run `sd` from Cargo's `bin` directory, `sd update` skips Cargo if the build inputs match the fingerprint in the running binary and any embedded checkout path still matches. It reports `synced: true`, `built: false`, and `installed: false`. A matching version number alone is not sufficient. Running a checkout build from `target` still requests installation.

If the inputs changed, the checkout moved, or the match cannot be verified, `sd update` runs `cargo install --path . --locked --bin sd --force`. Reinstalling refreshes the embedded checkout path. On Windows, it releases the running executable's file lock first while keeping a runnable copy, and verifies the installed binary after the build. A successful install reports all three fields as `true`.

`sd update -n` previews the update. It finds and verifies the checkout, but it does not contact a remote, sync, build, or install. The result has `dryRun: true`, and `current` tells whether the installed `sd` matches the local checkout. A sync can still bring new commits. Add `-z` to get the time of each step.

## Native maintenance commands

```text
cargo xtask lint
cargo xtask ci
cargo xtask check-catalogs
```

- `cargo xtask check-catalogs` verifies parity between `src/schema_catalog.json` and `src/command_contract_catalog.json`.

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
tools/soda-lints/        # Repository-specific Rust semantic and structural lints
xtask/                   # Rust CI runner, catalog checks, and CLI reference capture
fixtures/                # Shared test fixtures
docs/                    # Architecture, workflow, and contract documentation
extensions/
  copilot-cli/           # Copilot CLI preToolUse / preMcpToolCall raw-Git guard
  obsidian/              # Windows desktop Obsidian vault sync plugin
  oh-my-posh/            # Stream-first prompt integration
  vscode/                # VS Code extension
```
