# Rust lint policy

This is the first bounded lint-policy slice for the native Soda sidequest. It
constrains new Rust code before more product surface lands.

## Toolchain and gates

The measured local toolchain on September 8, 2026 is:

- `rustc 1.97.0`
- `cargo clippy 0.1.97`

This slice makes no minimum-supported-Rust claim. CI must choose and record that
policy before release work. Until then, validate the sidequest with:

```text
cargo fmt --manifest-path rust\Cargo.toml -- --check
cargo clippy --manifest-path rust\Cargo.toml --all-targets --all-features -- -D warnings
cargo test --manifest-path rust\Cargo.toml
cargo fmt --manifest-path rust\tools\soda-lints\Cargo.toml -- --check
cargo clippy --manifest-path rust\tools\soda-lints\Cargo.toml --all-targets --all-features -- -D warnings
cargo test --manifest-path rust\tools\soda-lints\Cargo.toml
$sources = Get-ChildItem rust\src -Recurse -Filter *.rs | ForEach-Object { $_.FullName }
cargo run --quiet --manifest-path rust\tools\soda-lints\Cargo.toml -- check --baseline rust\soda-lints-baseline.tsv $sources
```

## Current policy

- `unsafe_code` is forbidden in product and test code.
- Clippy's complete `all` group is enabled as warnings and promoted to errors
  by the gate command.
- `dbg_macro`, `todo`, and `unimplemented` are errors.
- `rustfmt` is pinned to the crate edition. No unmeasured width or layout
  limits are added.
- Semantic anti-slop checks remain dev-only work. The `soda-lints` checker now
  covers unsafe code, dynamic payloads, production output, and unchecked failure
  against declared source files and fixtures without adding a product runtime
  dependency.
- The dynamic-payload rule rejects by-value `serde_json::Value` function inputs.
  Borrowed JSON values used by internal canonicalization are allowed.
- The architecture rules reject child-process APIs and environment-variable
  configuration access in product and test code. CLI argument parsing through
  `std::env::args` remains allowed.
- `git2::CredentialHelper::execute` is the only indirect helper-process
  exception. It may run only from the HTTPS remote-auth provider in
  `src/git_engine.rs`, only for HTTPS username/password challenges, and only
  through the repository's configured Git credential helpers. The callback
  does not log credentials or helper output. This does not permit direct process
  APIs or arbitrary commands.
- Preserve the existing core-owned guard and lifecycle hook executor in
  `src/hook_protocol.rs`. It may invoke only the Git hook selected by the
  existing hook protocol. This does not permit new process paths.
- The `src/update_process.rs` runner may launch only the commands constructed
  by the `sd update` implementation: the current native executable's `sync`
  command and `cargo build --release --package soda-rs --bin sd`, both in the
  main Soda checkout. The semantic checker scopes direct process APIs to that
  source path and rejects literal executable names there.
- `src/review_worker_process.rs` may launch the current Rust executable as
  `sd vdiff --__vdiff-worker`, with no worker descendants. On Windows it uses a
  named, handle-isolating process API so captured caller output closes when the
  launcher exits. The semantic checker recognizes `windows_spawn::Command` and
  rejects its use outside this source path.
- Browser launch is separate from worker launch. `opener::open` is allowed
  only in `src/review_worker_process.rs`; direct calls and imports are rejected
  elsewhere. This permits the OS handler or configured browser without
  approving arbitrary process APIs.
- No other product or test source may launch processes or configured helpers.
- CI applies the semantic checker to every Rust source file under `rust/src`,
  including test modules. The standalone checker source under `rust/tools` is
  covered by its own fmt, Clippy, and test gates.
- The semantic checker compares those files against
  `rust/soda-lints-baseline.tsv`. The baseline captured 835 existing diagnostics
  across 38 files on September 30, 2026. It is keyed by path, rule, and the
  trimmed source line, so unrelated line shifts do not create false positives.
  CI fails for a new diagnostic and for a stale entry after debt is removed.
  Refresh it only after review of the complete diagnostic delta:

```text
$sources = Get-ChildItem rust\src -Recurse -Filter *.rs | ForEach-Object { $_.FullName }
cargo run --quiet --manifest-path rust\tools\soda-lints\Cargo.toml -- baseline rust\soda-lints-baseline.tsv $sources
```

## Anti-slop provenance and license boundary

The TypeScript anti-slop implementation in the main repository is vendored from
`https://github.com/dmmulroy/anti-slop` at commit
`6d538555cb151d4121ed51a27db81890eacf8ae9` under the MIT license. That source
and its license remain unchanged while the TypeScript product is still the
behavioral oracle.

The Rust conversion must be a clean-room, Rust-native reimplementation of the
observed rule contracts. Do not copy, line-translate, or mechanically port the
vendored implementation. Before removing the vendor attribution or license,
perform a provenance audit that proves no vendor-derived code remains in the
Rust lint tooling or fixtures. A compatible license basis is required for any
code that is not independently rewritten.

## Deferred semantic rules

The current fixture set covers six high-value boundaries:

- unsafe code
- production stdout
- unvalidated dynamic payloads
- unchecked failure in test or production paths
- child-process execution
- environment-variable configuration

The remaining semantic rules and broader compatibility evidence are deferred to
later slices.
