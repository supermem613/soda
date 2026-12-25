# Rust lint policy

This document defines the Rust formatting, Clippy, semantic, and structural lint policy enforced across the Soda workspace.

## Toolchain and gates

The authoritative workspace gate is `cargo xtask ci`, which checks formatting, Clippy, command-catalog parity, Lawgiver contract laws (`.lawgiver/laws/*.dl`), `tools/soda-lints`, and the full workspace test suite. To run the underlying lint and test commands individually:

```text
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace --locked
cargo xtask check-catalogs
lawgiver enforce -U
lawgiver test -U .lawgiver/laws
cargo run --quiet --package soda-lints -- check-ci src tests windows ui-contract xtask tools
cargo run --quiet --package soda-lints -- check-policy src tests windows ui-contract xtask tools
cargo run --quiet --package soda-lints -- check-structure src windows/src ui-contract/src xtask/src tools/soda-lints/src
```

For clone fixtures that require LF bytes, set `core.autocrlf=false` in
`RepoBuilder::remote_create` before checkout. Check the initial file bytes
directly. A clean status can reflect cached file metadata. The recovery suite
runs a mixed submit with an isolated `core.autocrlf=true` global configuration.

## Lawgiver laws vs `soda-lints`

Declarative repository contracts, single-owner write boundaries, golden-registry and CI integrity guards, and cross-file structural contracts live in `.lawgiver/laws/` and are enforced by `lawgiver enforce -U` with zero baseline entries:

- `.lawgiver/laws/golden-guards.dl`: `soda/no-lint-suppression`, `soda/no-ignored-tests`, `soda/single-owner-pending-write`, `soda/single-owner-streams-schema`, `soda/single-owner-config-write`, `soda/single-owner-conflict-write`, `soda/golden-registry-valid`, `soda/no-ci-bypass`.
- `.lawgiver/laws/contracts.dl`: `soda/single-letter-switches`, `soda/capture-flag-reserved`, `soda/no-production-output`, `soda/no-unchecked-failure`, `soda/no-unsafe-code`, `soda/no-process-spawn`, `soda/no-environment-config`, `soda/no-dynamic-boundary`, `soda/unguarded-platform-api`, `soda/single-letter-skill-switches`.
- `.lawgiver/laws/style-and-structure.dl`: `soda/no-known-test-doubles`, `soda/no-flake-masking-attr`, `soda/no-flake-masking-nextest`, `soda/colocated-test-modules`, `soda/rust-test-file-names`, `soda/no-public-glob-reexports`, `soda/no-explicit-unit-return`, `soda/module-cycle`, `soda/wide-directory`, `soda/long-file`, `soda/no-untested-law-pack`.

`tools/soda-lints` retains the remaining deep local flow, syntactic, and crate-model lints that are not pure declarative facts:

- `check` / `check-ci`: `no-long-cli-flags` (no exceptions, and the parser-level partner of `soda/single-letter-switches`), `no-native-tree-default-suppression`, `no-selected-tree-accent-bar`.
- `check-tests` / `check-policy`: `no-direct-test-sleep`, `no-unowned-test-network`, `no-recorder-busy-poll`, `no-flake-masking` (`catch_unwind` assertion retry loops), `no-colliding-test-temp-dir`, `no-tight-wall-clock-test-budget`, `cross-platform-dead-code`.
- `check-structure`: `tangle`, `field-leak`, `shallow-module`.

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
  application configuration access in product and test code. CLI argument parsing
  through `std::env::args` remains allowed. Native test desktop availability is
  detected through Windows APIs, not environment-variable overrides.
- No owned Rust source or test may read, enumerate, set, or remove process
  environment variables. The no-exception `no-environment-config` lint blocks
  `std::env::var`, `var_os`, `vars`, `vars_os`, `set_var`, `remove_var`, and
  aliased forms. Platform environment values, Git identity fallbacks, SSH
  overrides, and test isolation must use explicit arguments, constructors, or
  owned test paths instead.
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
- `src/review_vdiff.rs` may launch the resolved current executable as the
  private native vdiff worker. It must pass no browser URL or HTTP worker
  surface and must write readiness only after the native frame is created.
- `src/owned_process.rs` is the sole owned process boundary for sidequest
  setup/check work and SDK-prepared commands. It preserves the sidequest
  worktree cwd and inherited environment for existing setup/check callers,
  owns deadlines, concurrent binary stdin/stdout/stderr, and process-tree
  cleanup, and rejects literal executable names. Prepared commands must have
  an explicit cwd and inspectable arguments and environment overrides.
  Interactive callbacks use the same owner and capture budget, with explicit
  input closure and checked worker completion. `checkout_filter` prepares
  configured one-shot and process-v2 filters with SDK command and packet
  helpers; only this owner executes them. Filter consumer integration remains
  separately gated. Sidequest planning stays in `sidequest_process`; only
  execution uses the shared owner.
- Browser launch is prohibited for vdiff. The native worker boundary does not
  open a browser, HTTP worker, or static HTML surface.
- No other product or test source may launch processes or configured helpers.
- CI applies the semantic checker to every Rust source file under `src`,
  including test modules. The standalone checker source under `tools` is
  covered by its own fmt, Clippy, and test gates.
- CI also runs `check-policy` across `src`, `tests`, `windows`, `ui-contract`,
  `xtask`, and `tools`, including `unguarded-platform-api`, which rejects unguarded
  references to Windows-only (`soda_windows`, `soda_native_test_support`,
  `self_replace`, `windows_spawn`, `windows_sys`, `std::os::windows`) or
  Unix-only (`rustix`, `signal_hook`, `std::os::unix`) crates and modules
  outside matching `#[cfg(windows)]` / `#[cfg(unix)]` scopes, and
  `cross-platform-dead-code`, which rejects private functions, constants,
  statics, and private or crate-private `use` imports/re-exports compiled on
  both Windows and Unix/Linux whose only references live inside
  single-platform `#[cfg(...)]` scopes, so cross-platform compile,
  `-D dead-code`, and `-D unused-imports` breaks surface locally before push.
- CI also runs `check-env` across `src`, `tests`, `windows`,
  and `xtask` to block any direct environment-variable configuration,
  enumeration, mutation, or removal outside the linter's explicit test fixtures.
- The semantic checker reports every finding against the current owned Rust
  sources. It does not use a diagnostic baseline or suppress an existing
  finding. CI fails on any current finding.
- Native UI source is also checked by `soda-lints`. Windows FFI remains allowed
  to use unsafe blocks, while core Rust policy forbids them. The UI gate rejects
  tree-item prepaint combinations that suppress native icon and label painting,
  and it rejects selected-row accent-bar painting in file-row postpaint. CI fails on any current finding.

## Test-sleep source lint

`no-direct-test-sleep` rejects recognized real-time sleep calls in test code.
Run the dedicated profile with `cargo run --quiet --package soda-lints --
check-tests src tests windows ui-contract xtask`. The existing native lint
runner also invokes this profile. It reports source locations and exits 1 on
findings, 2 on input/parse errors, and 0 on success.

The checker recognizes `std::thread::{sleep,sleep_until}`,
`tokio::time::{sleep,sleep_until}`, and `async_std::task::sleep`, including lexical
import aliases and nested callbacks. It follows directly resolvable same-module
function wrappers. Local bindings, parameters, and unrelated functions shadow
imported names. A clock-control call does not exempt the rest of a file.

Source roots are explicit command arguments. Test context includes conventional
Cargo `tests` directories, `#[test]`, known async test attributes, test-only
`cfg` expressions on functions, modules, impls, and traits, and external modules
reached from those contexts, including
literal `#[path]` attributes. Directory discovery skips `fixtures`, `vendor`,
`target`, `.git`, and `.sd`. Custom Cargo test layouts need explicit source
selection and test attributes. This is source analysis, not compiler target or
type resolution: macro expansion, `include!`, function pointers, wildcard imports
other than `super::*`, and arbitrary cross-module wrappers are not analyzed.

Production backoff and blocking completion signals are unchanged. Existing
native-state polling and descendant-survival observation have these reviewed
rule-and-symbol boundaries. A sleep is allowed only inside a loop that retains
a recognized `Instant::now()` deadline comparison or deadline assertion. Other
sleeps in the same function or file still produce findings. This syntax guard
does not prove the helper's runtime behavior.

| Source | Reviewed symbol | Reason |
| --- | --- | --- |
| `src\hook_protocol.rs` | `tests::timeout_kills_hook_descendants` | Observe whether a killed descendant writes during the existing observation window. |
| `windows\tests\native_row_layout.rs` | `until`, `launch_capture` | Bounded native-layout condition and launcher process probes. |
| `windows\tests\native_usability_shell.rs` | `wait_for` | Bounded native-control state probes. |
| `windows\tests\native_diff_renderer.rs` | `capture_renderer_matrix_from_receipt_owned_executable` | Bounded native-window, control, and scroll-state probes. |
| `windows\tests\native_visual_shell.rs` | `native_shell_command_dispatch_obeys_loading_and_restores_source_actions` | Bounded native-source and command-state probes. |
| `windows\tests\native_visual_shell.rs` | `native_shell_refresh_and_source_controls_keep_filtered_identity` | Bounded native-source adoption probes. |

There are no file-wide suppressions, diagnostic baselines, or new timing limits.
Changes to these boundaries require review of their wait/observation contract.

## Native source policy lints

`check-policy` runs all ten native source policies. It is an opt-in
source-lint profile. It does not change `check`, `check-env`, `check-tests`, or
the existing lint runner. It does not add CI guards or a runtime test harness.
For example:

```text
cargo run --locked --offline --quiet --package soda-lints -- check-policy src tests windows ui-contract xtask tools bench build.rs
```

The command reports `path:line:column: rule: message`. Exit codes are 0 for no
findings, 1 for policy findings, and 2 for input or parse errors. Source selection,
test context, aliases, and discovery exclusions follow the test-sleep profile
above. Pass a configuration directory or file explicitly when it is outside
the selected roots. Only files named `nextest.toml` receive configuration checks.

| Native rule | Source contract |
| --- | --- |
| `no-known-test-doubles` | Reject known behavior-replacing mock attributes, macros, and constructors in test code. Names such as `MockSubject` alone do not trigger findings. |
| `no-unowned-test-network` | Require recognized test network APIs to use literal loopback destinations or locally traced loopback fixture addresses. |
| `no-direct-test-sleep` | Preserve the sleep rule and reviewed symbol boundaries above. |
| `no-recorder-busy-poll` | Reject a loop that observes known local recorder state and calls a recognized sleep or yield. Blocking completion receives remain allowed. |
| `no-flake-masking` | Reject known retry/timeout attributes, recognized assertion retry loops, and positive nextest retry counts. |
| `no-colliding-test-temp-dir` | Reject `temp_dir().join(...)` test paths without a static `Atomic*` counter or `Uuid::new_v4()` / `Uuid::now_v7()`. |
| `no-tight-wall-clock-test-budget` | Reject sub-200ms wall-clock `Instant::elapsed()` assertions in test code. Assert deterministic work bounds or completion signals instead. |
| `colocated-test-modules` | Reject absolute or lexically escaping literal `#[path]` values on external test-only modules. Preserve inline modules and Cargo integration tests. |
| `rust-test-file-names` | Require lowercase ASCII snake_case test-source stems. Digits are allowed after the first character. Preserve `main.rs` and `mod.rs`. |
| `no-public-glob-reexports` | Reject unrestricted public glob reexports through public inline-module paths. Preserve private/restricted imports and block-local items. |
| `no-explicit-unit-return` | Reject literal redundant `-> ()` on implemented functions, methods, and trait default bodies. Preserve non-unit types, ABI functions, and bodyless contracts. |

The mock recognizers cover `mockall::automock`, `mocktopus::macros::mockable`,
`mockall::mock!`, `mockers::mock!`, `mockito::mock`, Mockito server constructors,
`wiremock::Mock::given`, HTTPMock server constructors, and
`mockers::Scenario::new`. Test-only `cfg_attr` forms and resolvable import aliases
are checked. Arbitrary hand-written bindings, fake responses, and observation
spies cannot be classified from names alone. They are not blanket violations.

Network recognition covers standard/Tokio TCP listener and UDP socket binding,
TCP `connect`/`connect_timeout`, UDP `connect`/`send_to`, and Tiny HTTP server
constructors. UDP method calls require a locally recognized socket. Fully
qualified calls check the destination argument, not the socket argument.
Literal loopback IP/socket addresses, localhost IP constants, common socket
address constructors, and local fixture `local_addr`/`server_addr` results are
recognized. A known assignment, `set_ip`, or mutable-reference borrow invalidates
the local address evidence. Pattern borrows in local, conditional, and match
bindings share this check. Invalidation survives nested lexical scopes.
This does not prove socket ownership, unmatched-request rejection, or runtime
network isolation. Hostnames, addresses stored in object fields, arbitrary HTTP
clients, macro expansion, and general interprocedural/type/alias analysis are
outside this rule's coverage.

Recorder recognition covers local standard atomic counters, mutexes/RwLocks,
standard/Tokio channels, Crossbeam channels, and recognized `Arc` wrappers.
The observation methods are `load`, `len`, `is_empty`, and `try_recv`. Sleep and
yield calls are checked in the same lexical loop. Separate callable bodies do
not supply evidence for an enclosing loop. Other synchronization APIs and
unresolved recorder fields are not inferred.

Flake masking covers `test_retry::retry`, `flaky_test::flaky_test`, and
`ntest::timeout`. The assertion-loop recognizer checks a direct
`catch_unwind` call containing assertions, an `is_ok` test, and a return/break
on success inside a loop. It does not infer arbitrary retry helpers or historical
timeout increases. TOML parsing checks positive integer `retries` and retry-table
`count` values in nextest profiles and overrides. Strings and unrelated timing
budgets remain unchanged. Invalid TOML is an input error, not a clean scan.

Comment analysis protects tokenized string/byte/raw/character literals and
handles nested block comments. Rust doc comments, SPDX/Copyright markers, and
MIT permission text remain allowed. An ordinary comment block is also allowed
when a line starts with `WHY:`, `SAFETY:`, `WARNING:`, or `INVARIANT:` after
whitespace. The marker covers the complete explanation. This is a source-format
policy, not a judgment that every existing unmarked rationale is bad prose.

Module-path checks include external modules in callable bodies and inherit
test context from their enclosing items. They normalize separators and dot
components without resolving
the filesystem or Cargo metadata. Public-glob checks treat each selected source
file as an analysis root. They follow public inline modules, not cross-file
export reachability. Filename checks apply only to discovered test-only sources.
Return-type findings start at the function signature, including its qualifiers.
No rule removes required Rust return types or requires JavaScript test suffixes.

The November 19, 2026 adoption scan of the command above reports 379 findings:
362 ordinary-comment findings, 7 external test-module path findings, 6 recorder
polling loops, and 4 network calls with unproven local endpoint evidence. These
are adoption findings, not test failures or proof of unsafe network use. Existing
source is not rewritten or suppressed to make the new profile pass. Other rules
have no matches in this selected corpus; their executable fixtures verify the
recognized good and bad forms. No full semantic-coverage claim is made.

## Structural architecture checks

Run the structural architecture profile directly when auditing crate and module
boundaries:

```sh
cargo run --quiet --package soda-lints -- check-structure src windows/src ui-contract/src xtask/src tools/soda-lints/src
```

This profile is a standalone adoption tool, like `check-policy`. It leaves the
existing CI commands (`check`, `check-env`, and `check-tests`) unchanged. Output
uses the same `path:line:column: rule: message` format and exits `0` when clean,
`1` when structural findings exist, and `2` when an input path cannot be read or
a Rust source file fails to parse.

The profile enforces six structural rules across each crate rooted at `lib.rs`,
`main.rs`, or an explicit input file:

| Rule | What it checks |
| --- | --- |
| `module-cycle` | Direct or transitive sibling module cycles under a shared parent module, with a shortest cycle witness and tie symbol. |
| `tangle` | Strongly connected item groups (`>= 2` items) spanning more than one module, or exceeding 7 mutually dependent items within a single module. `impl` blocks attach to the type's home module so relocating an `impl` cannot hide a tangle. |
| `field-leak` | Outside code mutating or invoking a mutating operation on a struct field (or a `&mut self.<field>` getter) while the struct guards other fields with its own methods. Pure data bags (no guarded fields) and read-only queries on immutable `&T` references are exempt. |
| `shallow-module` | Exposed non-root modules that expose more than 7 non-delegation functions, or expose 1..=7 functions that are all single-expression forwarding wrappers over deeper modules. |
| `wide-directory` | Directories holding more than 15 Rust entries (`.rs` files plus subdirectories containing Rust files). |
| `long-file` | Rust files exceeding 2,000 lines. |

Thresholds are measured on `soda`'s production Rust tree (117 production files
across 7 directories): 6 of 7 directories hold 1..=7 Rust entries (`src/` holds
101); file lengths sit at p50 = 696, p75 = 1,657, p85 = 2,023, and p90 = 2,500
lines, so 2,000 lines separates normal modules from oversized outliers.

Coverage boundaries are explicit: analysis uses `syn` AST parsing without a
Rust type checker or Cargo metadata expansion. `#[cfg(test)]` modules and items
are excluded. Macro-generated items, trait-method dispatch on erased types, and
cross-crate re-exports are not resolved. `field-leak` tracks local bindings,
parameters, and `&mut self.<field>` getters within a crate; it treats immutable
`&T` method calls as reads unless the method is an interior-mutability mutator.

These six rule contracts were cleanly reimplemented in Rust from the published
rule descriptions of `https://github.com/deterministic-machines/deslop-please`
at MIT commit `f678d10d6e6860e70900ceae919e2d769b0a11ae`. No upstream code was
copied.

The adoption scan of the command above reports 44 findings across the five
production crates: 18 `long-file`, 15 `field-leak`, 5 `module-cycle`, 4
`tangle`, 1 `wide-directory`, and 0 `shallow-module` (with 0 findings in
`tools/soda-lints/src/structure`). Existing code is not refactored or suppressed
to make the adoption profile pass.

## Anti-slop provenance and license boundary

The historical TypeScript anti-slop rules originated from
`https://github.com/dmmulroy/anti-slop` at commit
`6d538555cb151d4121ed51a27db81890eacf8ae9` under the MIT license. The
TypeScript product and oracle have been retired from this repository; `tools/soda-lints`
is a clean-room, Rust-native implementation of the repository lint contracts. Do
not copy or mechanically translate upstream code into the Rust lint tooling or
fixtures without a compatible license basis.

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
