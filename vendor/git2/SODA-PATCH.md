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

Only `src/build.rs`, `src/lib.rs`, and `src/odb.rs` differ from the imported files:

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

The root Cargo patch selects this package. It is excluded from workspace
membership because upstream dependency internals are not Soda application
source. Soda's semantic checker continues to cover `src`. Validate the
edited upstream file separately with Rust 2021 formatting. The added
`tests/soda_checkout.rs` is a standalone Rust test source. Compile it with
`rustc --edition=2021 --test`, `--extern git2=<workspace-built-git2-rlib>`,
and `-L dependency=<workspace-target-debug-deps>`, then run the test executable.
It needs no upstream dev-dependencies. Cargo cannot test an excluded dependency
with `cargo test --package git2` from this workspace.

The tests preserve the predecessor's per-file selected-path oracle and full
fixture file snapshots. They qualify FORCE ordering, SAFE conflicts, literal
paths, native errors, attached/target index fields, and the normal FORCE writer
control. Upstream's unchanged lint debt is not Soda lint debt and must not be
fixed or suppressed in this patch.
