# Soda Repository Instructions

## Version control

- Use `sd` for all version control commands in this repository. Never run raw `git`.
- Never add a `Co-authored-by` trailer to commit messages.

## Mandatory local validation gates

Targeted `cargo test --lib <filter>` does not run `rustfmt`, Clippy `-D warnings`, catalog parity, or `soda-lints`. Always run the workspace gates below:

1. **Before every `sd submit` touching Rust code:** run `cargo xtask lint` and `cargo xtask check-golden-paths --protect-guards`.
   - Enforces the exact static CI prefix: `check-test-targets`, `check-catalogs`, `cargo fmt --all -- --check`, workspace Clippy (`-D warnings`), `soda-lints` (`check-ci`, `check-structure`, `check-policy`), and the golden-path drift lock.
   - Run `cargo fmt --all` when formatting fails.
2. **Before pushing to `main`:** run `cargo xtask ci` and `cargo xtask check-golden-paths --protect-guards --base origin/main`.
   - Also run extension suites when `extensions/` changes (`extensions/obsidian`, `extensions/vscode`, `extensions/copilot-cli`).
3. **Windows `target/` lock workaround (`LNK1104`):** if `rust-analyzer` holds `target/`, run Cargo commands with a temporary `CARGO_TARGET_DIR` outside the repo and delete it before finishing.

## Repo lint & cross-platform rules

- **Comments (`no-prose-comments`):** Do not add plain `//` narration comments. Use `///` doc comments on items or `// WHY:` / `// INVARIANT:` / `// SAFETY:` / `// WARNING:` for non-obvious rationale.
- **File length (`long-file`):** Keep files in `src/`, `windows/`, `ui-contract/`, and `xtask/` at or below 2000 lines; extract large test suites into sibling `*_tests.rs` modules.
- **Unchecked failure (`no-unchecked-failure`):** Do not use `.unwrap()` or `.expect()` in `src/` (including tests). Use `.required(...)` / `.required_err(...)` in `src/` tests.
- **Environment variables (`no-environment-config`):** Do not read process env vars in `src/` outside explicitly allowlisted OS boundaries in `tools/soda-lints/src/main.rs`.
- **Cross-platform CI (Windows + Linux):** Both Windows and Linux run `cargo xtask ci`. Never rely on host `Path::is_absolute()` to validate Windows drive/UNC path literals in cross-platform tests, keep temp directories unique per test run, and prefer `cfg!(windows)` (or a parameterized helper) over `#[cfg(windows)]` for pure branch logic so Clippy sees identical control flow on both OSes.
