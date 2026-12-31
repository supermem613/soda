# Local git2 patch

Marcus Markiewicz (supermem613) approved this local patch for Soda checkout selection.

Source: the existing crates.io `git2` 0.21.0 package, imported from the local
Cargo registry. Upstream: <https://github.com/rust-lang/git2-rs>.
The package retains `LICENSE-MIT`, `LICENSE-APACHE`, its `Cargo.toml` package
metadata, and `.cargo_vcs_info.json`. Unused upstream extras (`examples/`,
`.github/`, `ci/`, `CHANGELOG.md`, `CONTRIBUTING.md`, `FUNDING.json`,
`triagebot.toml`, `Cargo.lock`, `Cargo.toml.orig`, `.cargo-ok`) and the
`[[example]]` manifest targets were trimmed. No registry cache file was changed.
The upstream package records commit `dffaf272eb0e62ac15b74283c4e488252db9afc3`.

Only `src/build.rs`, `src/lib.rs`, `src/merge.rs`, `src/odb.rs`, and `src/remote.rs` differ from the
imported files:

1. `src/build.rs` adds the safe `CheckoutBuilder::dry_run_with_notifications()`
   setter. The setter clears legacy `GIT_CHECKOUT_NONE` and enables the existing
   native `GIT_CHECKOUT_DRY_RUN` bit from libgit2 1.9.7's `include/git2/checkout.h`.
   It preserves the current FORCE/SAFE policy and all other options. Existing
   `dry_run()` behavior is unchanged.
2. `src/odb.rs` and `src/lib.rs` add `Odb::add_writepack_backend()` together with
   `OdbWritepackBackend`, `OdbWritepack`, and `WritepackProgress`. This registers
   a writepack-only `git_odb_backend` (with `foreach` returning `0` because
   libgit2's `git_odb_foreach` does not null-check `backend->foreach`, `free`
   reclaiming the boxed backend, and `commit` refreshing the ODB after the custom
   writer finishes) so Soda can run parallel pack indexing during `sd clone`
   while keeping 100% of libgit2's transport, authentication, TLS, and default
   ODB read backends intact. No dependency version or feature change is part of
   this patch.
3. `src/remote.rs` adds `Remote::connect_auth_ext()`, a safe wrapper around
   libgit2 1.9.7's `git_remote_connect_ext` using the existing
   `libgit2_sys::git_remote_connect_options` layout. This allows `sd clone` to
   open the initial authenticated connection with explicit redirect policy and
   custom HTTP headers, inspect advertised refs and `default_branch()`, and
   reuse the same connection for an explicit `refs/heads/*` fetch without
   triggering libgit2's `"HEAD"` DWIM expansion or a second `/info/refs`
   request.
4. `src/merge.rs` makes `MergeFileResult::content()` return an empty slice when
   libgit2 returns a null pointer, as it does for a binary side. The import made
   a slice from the null pointer, which is undefined behavior and aborts a build
   with debug assertions.

The root Cargo patch selects this package as a workspace path dependency
(`vendor/git2`, opting out of workspace Clippy lints in its own `Cargo.toml`).
Soda's semantic checker continues to cover `src`. Validate the edited upstream
files separately with Rust 2021 formatting. The added
`tests/cases/soda_checkout.rs` module is mounted by `tests/integration.rs`,
which `cargo xtask ci` builds and runs automatically in the workspace test
graph (and fails loudly if the `git2` integration target is missing).

The tests preserve the predecessor's per-file selected-path oracle and full
fixture file snapshots. They qualify FORCE ordering, SAFE conflicts, literal
paths, native errors, attached/target index fields, and the normal FORCE writer
control. Upstream's unchanged lint debt is not Soda lint debt and must not be
fixed or suppressed in this patch.
