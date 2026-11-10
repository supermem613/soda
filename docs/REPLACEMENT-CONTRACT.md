# Soda Rust replacement contract

## Status and scope

This is the authoritative replacement contract for the accepted Rust-only Soda
product. It freezes the compatibility obligations and the v1 release boundary;
it does not redefine existing Soda behavior. Detailed semantics remain in the
existing repository contracts:

- [Git coverage](./GIT-COVERAGE.md)
- [Git interlock](./GIT-INTERLOCK.md)
- [DPK pack format](./PACK-FORMAT.md)
- [Journal and recovery](./JOURNAL.md)
- [Sidequests and worktrees](./SIDEQUEST.md)
- [Differential contract ledger](../test/contracts/ledger.json)

Rust v1 is a replacement implementation, not a reduced product. Existing
supported behavior remains in scope unless this contract explicitly marks it
deferred. Any behavior that is not implemented or proven compatible must fail
before mutation with an explicit diagnostic.

## Runtime invariants

- The shipped product is Rust-only. It has no TypeScript or Node runtime
  dependency, and it has no C++ fallback.
- Product behavior has no general-purpose child-process fallback. Approved
  host boundaries are the existing Git guard and lifecycle hook executor, the
  `sd update` runner's fixed native `sd sync` and Cargo release-build commands in the main
  Soda checkout, configured HTTPS Git credential helpers, the Soda-owned
  native `sd vdiff` worker, configured one-shot clean/smudge and process-v2
  filters, and the approved sidequest dependency setup/check process boundary.
  The VDiff worker starts no descendants. It owns the native viewer window;
  it does not launch a browser or HTTP viewer. Its authenticated loopback
  control service only handles native review actions. These exceptions do not
  permit arbitrary commands, Git CLI fallback, or additional helper processes.
- TypeScript and the Git CLI are test, differential, and migration-oracle
  inputs only. There is no production TypeScript fallback and no production Git
  CLI fallback.
- All repository and durable-state mutations are preflighted, serialized where
  required, and committed through the existing atomic-write, journal, lock, and
  recovery contracts. A failed preflight leaves the filesystem, repository,
  refs, index, and Soda state unchanged.
- Unsupported input, future state, ambiguous repository format, lock loss, or
  an unproven integration fails closed with an explicit error, stable error
  shape, and the existing non-zero exit behavior.
- A lock compromise is not success. The operation reports the structured
  compromise and is safe to retry according to the existing recovery contract.

## CLI and observable contracts

The Rust CLI preserves the existing command grammar, positional arguments,
flags, aliases, validation order, and command-specific usage errors. It
preserves the JSON envelope and data shapes, error fields and messages,
exit-code meanings, stdout/stderr separation, output ordering, and streaming
behavior. JSON remains the machine interface; human diagnostics do not leak
into stdout when stdout is a JSON stream.

The compatibility surface includes named streams, changelists and chunk
ownership, submit/assign/chunk/revert/rewind/reword, status/diff/history,
labels, shelf, pack/apply, pull/push/sync, conflicts and continuation, doctor,
recovery, and sidequest commands. Read-only commands remain read-only, and
preview modes do not write state. A new Rust error must use the established
error and exit-code contract rather than a success-shaped fallback.

Exact command semantics, including intentionally raw-Git operations and
structured lifecycle-hook reporting, are taken from the linked documents and
the differential fixtures. This contract does not create a second CLI grammar.

Static VDiff HTML export (`sd vdiff -o <file>`) is unsupported and fails with an
explicit diagnostic. The native live viewer, captured JSON (`sd vdiff -p` /
`-i`) and DPK inputs remain supported; use `sd diff` for JSON capture.

## Durable state and recovery contracts

Rust v1 reads, writes, migrates, and rejects `.sd` state with the current Soda
schema and migration rules. It preserves store scope, path ownership,
version fields, current-only or doctor-fix policies, lock domains,
classification, and the refusal of unregistered durable writes. Legacy,
future, mixed, unreadable, or otherwise unsupported state is reported
explicitly; it is not silently interpreted as current state.

The implementation preserves:

- `.sd` workspace, worktree, profile, journal, undo, shelf, conflict, pack, and
  recovery artifacts, including their schemas and migration behavior;
- append-only journal begin/end records, exact event IDs, structured error and
  hook evidence, integrated paths, and the distinction between forensic records
  and authoritative recovery artifacts;
- undo/redo exact-event addressing, drift capture, snapshot retention, redo
  invalidation, and recovery transactions;
- atomic writes, publication ordering, lock acquisition and stale-lock rules,
  compromise detection, fail-closed recovery, and retry semantics; and
- DPK validation and apply preflight. Every record is checked before any
  pending change or file is created, changed, or deleted. DPK facet and manifest
  semantics are those in [PACK-FORMAT.md](./PACK-FORMAT.md).

Crash recovery must leave either the prior committed state or a recoverable
forward state with explicit evidence. It must never report completion for a
partially applied mutation.

## Git/repository compatibility profile

Rust v1 targets SHA-1 Git repositories only. It must detect a SHA-256 repository
before mutation and fail with an explicit unsupported-repository error. SHA-256
support is deferred to a later release; no partial or silent SHA-256 mode is
allowed.

The implementation uses git2-rs/libgit2 for repository operations and gix
conversion components within the approved native adapter. This is an
implementation choice, not a claim that either library provides complete Soda
parity. Source-specific differential gates still determine acceptance.

The compatibility profile preserves raw-Git coexistence and the complete
supported Git surface: object and ref operations, index and worktree
materialization, streams, sidequests/worktrees, sparse checkout, filters and
EOL forms, merge and rebase including conflict/abort behavior, remotes and
authentication, hooks and interlock state, and configured repository
settings. Git interlock behavior remains coexistence, not replacement:
managed guard hooks, prior hook paths, lifecycle hook exactly-once behavior,
provenance, doctor, and uninit retain the contracts in
[GIT-INTERLOCK.md](./GIT-INTERLOCK.md).

Raw Git must continue to observe Soda's interlock where the existing product
does so, while raw-Git operations that are intentionally outside Soda's
workflow remain usable without corrupting `.sd` state. Filter-aware reads and
writes must preserve the distinction between Git blob form and worktree form.
Merge, rebase, fetch, pull, push, force-with-lease, and auth failures must
preserve their current mutation and error boundaries.

## External integration policy

No supported integration may be silently removed, downgraded, or relabeled as
optional merely because the runtime is Rust. The compatibility set includes
repository guard and lifecycle hooks, clean/smudge filters and EOL rules,
credential helpers, SSH helpers and authentication, editors, browsers, and
configured external tools.

The accepted design must provide an in-process Rust implementation or an
explicitly approved host/API boundary for each integration while preserving
arguments, environment/configuration meaning, output capture, exit/error
behavior, and exactly-once rules. The repository guard and lifecycle hook
boundary is one approved host-process exception: the
core-owned executor may invoke `pre-commit`, `reference-transaction`,
`pre-push`, `post-merge`, and `post-checkout` through Git's shell resolution
on Windows, or directly on other platforms. This exception is not a general
command-runner API and does not permit product-wide child-process fallbacks.

Configured clean/smudge and process-v2 filters use the owned filter process
boundary. Required failures are errors. Optional failures report diagnostics
and preserve the input at that filter stage. Process-v2 takes precedence, with
one owned process per conversion rather than a retained batch process.
Sidequest dependency setup and checks use their approved lifecycle and process
owner. The retained G8 fake-tool evidence proves the measured Windows fixture
contracts, not untested package-manager ecosystems or Unix runtime behavior.

If feasibility, security, or parity is unproven for any integration, the
integration remains an open acceptance decision below. Until resolved, the
affected operation must refuse before mutation with an explicit unsupported
integration error. It must not silently deprecate hooks, filters, credential
helpers, SSH helpers, editors, browsers, or configured tools.

### Native SSH transport

Fetch, push, lease publication, and prune use the named remote with an
operation-scoped, read-only configuration snapshot. Host mapping does not
rewrite repository configuration or discard configured refspecs, tracking,
tag, or prune settings. No Git, SSH, or shell process is started.
The scoped snapshot respects `GIT_CONFIG_GLOBAL`, `GIT_CONFIG_SYSTEM`, and
`GIT_CONFIG_NOSYSTEM` before it checks Git SSH command overrides.

The user `~/.ssh/config` supports `Host` patterns and exclusions, first-value
`HostName`/`User`/`Port` selection, additive `IdentityFile`, `IdentitiesOnly`,
`IdentityAgent none`, and existing-key host verification. Explicit URI user
and port take precedence. Identity paths support home-relative paths and
`%d`, `%h`, `%n`, `%r`, `%p`, and `%%`. File credentials are tried once per
operation. Without `IdentitiesOnly yes` or `IdentityAgent none`, the native
SDK's platform agent is tried first. Windows uses the SDK's Pageant/OpenSSH
selection; no process-wide agent socket is changed.

Host trust uses `UserKnownHostsFile`, explicit `GlobalKnownHostsFile`, or the
default user `known_hosts` files. Plain, hashed, and revoked host-key records
are checked against the selected endpoint. Unknown, changed, or revoked keys
fail. Native transport does not prompt, accept new keys, or disable trust.

Explicit agent socket selection, Git SSH command overrides, `Include`, `Match`,
proxies, unsupported SSH options, and interactive authentication remain typed
unsupported forms.
An occupied SDK App configuration level or a Git URL rule that rewrites the
mapped destination also fails before transport. These bounds are not full
OpenSSH configuration parity. Custom credential providers remain available;
HTTPS authentication is unchanged.

## Platform and distribution scope

Rust v1 is Windows-first and is distributed as an MSI through winget. The
installer, upgrade, repair, uninstall, per-user/per-machine state behavior,
Windows path handling, file locking, and JSON stream behavior are part of the
platform contract. The signing provider is deferred and is not implied by this
contract.

The shipped Windows runtime remains independent of Node, TypeScript, Git CLI,
shell availability, and package-manager shims. Platform-specific failures are
explicit and preserve the CLI error and exit contracts. Non-Windows builds or
distribution channels are not a v1 acceptance claim unless separately gated.

## Differential oracle and acceptance gates

The current TypeScript behavior, Git CLI behavior where it is the existing
oracle, checked-in fixtures, and [test/contracts/ledger.json](../test/contracts/ledger.json)
are differential evidence only. The ledger's measured spawn counts are a
baseline for the current implementation, not permission for Rust product
spawns, except for the approved host boundaries above. Rust acceptance
requires the same observable contract with no child-process dependency outside
those explicitly scoped exceptions.

The frozen TypeScript baseline control is test-only calibration, invoked with
`cargo test --locked --manifest-path rust/Cargo.toml --test behavior_parity_baseline -- --ignored --nocapture`.
It runs Node against the sealed `0.50.4` bundle. Native git2 seeds owned
disposable repositories. The reference may run Git only inside those fixtures;
retained bundle notices remain part of the fixture.
The owned profile explicitly disables grits, and the `tdiff` route is excluded.
Missing or changed oracle payloads fail closed. This baseline is not a parity
claim or a production runtime dependency.
The non-ignored `baseline_frozen_oracle_is_available_and_sealed` test enforces
the pinned manifest, payload hashes and inventory in the existing workspace
test lane used by `cargo xtask ci`. Live calibration remains an explicit run;
its default ignored result is not acceptance evidence.

### Current campaign residuals

The G11 `help-bare` and `vdiff-html` goldens are preserved as approved historical
departures for static-export retirement, not matching cases. The remaining
matching catalog and the retirement refusal tests retain separate assertions.

Cross-written recovery registry import has controls in both directions.
The explicit bidirectional pending/stream/carried-conflict controls also pass.
Native startup verifies and directly reuses healthy managed hooks from the
frozen writer without writing hooks, configuration or fictional provenance.
The no-prior case requires the configured owned location, all exact hook bodies,
the developer-marker policy and no prior-hook dispatch pointer. Existing
provenance is validated. Missing ownership records still block repair,
restoration and incomplete installations rather than guess prior hooks.
Native carried pull records use absolute owned workspace paths so the frozen
auto-discovery lookup retains the existing open record. `haveRev`, `openedAt`,
changelist timestamps and ownership retain their meanings and values. Conflict
base/ours/theirs provenance stays in the conflict record. Pending publication
uses the existing submit lock and restores prior pending bytes on rollback.
Native layout prepares the shared unsubmit lock sentinel without replacing
existing sentinel contents or foreign lease state.
The controls cover subsequent reads, unresolved pack refusal, resolved archive
content, unaffected pending work, protected repository state and cleanup.
They do not establish all G13 state families or complete the campaign.
Absolute and repository-relative `workspacePath` spellings identify the same
owned path; that source-specific representation comparison does not excuse
changes to revision identity, timestamps, owners, refs, index or file bytes.
Native status and opened include carried conflicts with their live owners.

Accepted publication proof485 covers the published `refs/heads/<branch>` PR
`sourceRef`, ISO `boundAt` and `updatedAt`, and subsequent `history stack`
consumption in both writer directions. Native publication preserves an existing
binding time and valid extension fields, updates the last-seen remote tip, and
retains explicit target ownership. This closes the former publication metadata
gap within that proof's scope. It does not establish the remaining G13 state
families or authorize a transport-policy change or universal metadata oracle.

The live basic restart and journal/revert/undo/redo tests now use the sealed
TypeScript 0.50.4 bundle in both writer directions, with same-runtime controls
and continued writes. The suite separates 12 successful interoperability/control
cases, four positive unknown-history round trips and two known-reference-defect
controls. The latter are not successful post-refusal interoperability.
Native shelf readers retain exact local-edit refusal and immediate continued
mutation. Frozen shelf readers prove successful continued writes before refusal,
then exact refusal protection and exit 2 on the next guarded write, with
`soda: internal error: soda: unsubmit-guard is locked by another sd operation.`
and unchanged protected state. The frozen error-exit path leaves its worker
lease held. Post-refusal frozen-reader mutation remains unproved; the defect
does not authorize a bundle edit, lock removal, lease bypass or recovery waiver.

The frozen version-1 history reader retains unknown JSON properties on the
history object and existing operation records when it rewrites the history.
Native history now preserves those fields through undo, redo and a subsequent
mutation, using real revert records with valid known fields. Existing validation
of known fields is unchanged. This does not establish unknown-field preservation
for every nested snapshot, stash or manifest type.

Real non-cone/cone ordinary-index reset, actual sparse-directory-index refusal,
and public top-level/nested cone start and selected print now have bounded
controls. Ordinary-index hard reset now uses target-tree sparse selection and
publishes the corresponding skip flags. Git-CLI controls cover cone/non-cone
patterns, new target files, rule order and protected untracked files and
directories, with exact worktree and index comparisons. This is bounded reset
evidence, not universal sparse-checkout acceptance. Rust also preserves unmaterialized
skip-worktree entries during discovery and status, while retaining real
selected-path deletes, edits and staged changes. The frozen writer still
discovers absent skipped files as pending deletes. Unsupported `sdir` format and
other unproved sparse operations remain explicit. Existing pending records are
not automatically discarded.
Windows privilege-1314 real-link checks and Unix executable/real-link/G8 runtime
remain unproved. The four-case scaling results and accepted local performance
limit are described in [Git coverage](./GIT-COVERAGE.md). The current checker still reports
169 in `tests/support/dpk_sidequest.rs` / 7 in `src/dpk_ops.rs` / 0 in
`src/git_engine.rs` and is not a clean result. Accepted497 whole-`src` checking
passes with zero unbaselined findings and zero stale entries against the unchanged
852-row baseline. This is a baseline gate, not a debt-free semantic result.
The current exact three-file check exits 1 with 176 `no-unchecked-failure`
diagnostics. A fresh whole-`src` baseline-relative check passes; inherited rows
are unchanged. The separate historical 331 whole-support-directory measurement
has a different scope and was not repeated.
Local `cargo xtask ci` can run with these limits recorded. A passing run does not
establish full replacement parity. Historical raw binary
`c1a2ef1` remains UNVERIFIED / UNAVAILABLE / NOT WAIVED, separate from the
approved historical two-document gap.

### Local campaign closeout boundary

This is the local account for Marcus Markiewicz (marcusm), not campaign
completion or a replacement certification. Existing accepted evidence remains
the authority for implemented rows; the sparse controls above add only their
named scope. No original plan row is automatically closed.

| Original plan criteria | Local state and remaining boundary |
| --- | --- |
| `baseline-oracle` | Sealed test-only reference and live provenance checks are banked. Historical raw binary `c1a2ef1` remains UNVERIFIED / UNAVAILABLE / NOT WAIVED. |
| `remote-publish` | Accepted lease-race, receive-rejection and publication controls remain banked; no new transport policy. |
| `sidequest-protocol`, `sidequest-identity` | Accepted root/start/finish protocol and fold/refresh identity controls remain banked. Nested cone start matches the frozen consumer. Rust discovery and status preserve unmaterialized skip-worktree entries; the frozen writer retains its false-delete defect. |
| `recovery-registry`, `pending-pack`, `historical-pack` | Accepted populated recovery/import, carried-conflict refusal/resolution, recipient, facet and historical selection controls remain banked. |
| `file-history`, `history-stack` | Accepted operand, range, pickaxe, graph, binding and stack controls remain banked. |
| `vdiff-static-export-retirement` | Approved retirement and refusal controls remain banked. The two historical golden departures are not matching cases. |
| `ssh-auth` | Accepted bounded configuration, trust, credential and endpoint controls remain banked; unsupported OpenSSH forms remain explicit. |
| `filter-policy`, `filter-integration`, `sdk-stage-clean`, `sdk-checkout-reset` | Accepted public and SDK conversion, identity, failure-order and rollback controls remain banked. Ordinary-index sparse reset now selects from target patterns and retains skip flags in the named Git-CLI controls above. The approved local git2 DRY_RUN setter enables one state-safe selection batch on healthy input, with ordered per-leaf policy replay on error. The unchanged four-case scaling test passes state controls. Decision539 accepts the measured local performance limit only; all other limitations remain. |
| `sidequest-policy`, `sidequest-processes` | Approved G8 process boundary and Windows controls remain banked. Unix G8 runtime proof requires a capable host; WSL cargo-not-found is not success. |
| `parity-gate` | Accepted pending/conflict/stream/recovery/pack/publication and basic/journal/undo/redo/shelf scopes stand. Unknown fields are proved only at the explicitly named entry/history/operation/publication scopes, not every nested snapshot or manifest. Frozen post-refusal continuation, Windows real links and Unix executable/link/G8 proof remain unavailable. Local CI does not resolve these proof gaps. |
| `closeout` | Local residuals and limitations are recorded here and in the active POR. No migration, adoption, shipping or automatic plan/POR completion follows. |

The Q3 correction preserves selected-policy error priority while removing
per-leaf native selection from healthy input. It uses a safe additive setter
in the local git2 0.21.0 package, not a custom diff planner or native C change.
The four-case timing and protected-state results are recorded in
`GIT-COVERAGE.md`. The largest SDK case fell from the retained 780.527683-second
RED to 14.938396 seconds, versus 0.545835 seconds native in the corrected run.
The test has no numeric timing assertion. Its state PASS alone does not establish
speed acceptance. In POR decision539, Marcus Markiewicz (marcusm) explicitly
accepted SDK 14.938396 seconds versus native 0.545835 seconds on 13,544 index
entries / 256 selected paths as a documented local performance limit and
approved proceeding to remaining local verification. This is not native parity
or a numeric SLA. It waives no sparse, platform, frozen-runtime, historical-binary
or semantic proof obligation. Local CI can run without changing those limitations.

A subsequent full-root-only pathspec omission trial passed the unchanged state
controls but did not improve the two 256-selected workloads. The largest SDK
case took 16.458194 seconds versus 0.637828 seconds native, an increase of
1.519798 SDK seconds over the preceding run. The trial was removed and the
preceding engine restored exactly. This falsified performance correction is
not an accepted product change or a speed waiver. The complete successor
measurements and differences are in `GIT-COVERAGE.md`.

Acceptance requires evidence from the existing contract suites plus focused
Rust fixtures for each gate:

| Gate | Required evidence |
| --- | --- |
| One reversible local mutation | Perform one supported local mutation, record the expected JSON/state/journal result, undo it, redo it, and prove the final worktree and durable state match the starting state. |
| State compatibility | Read current and supported legacy `.sd` fixtures, run required migrations, reject future/mixed/unreadable/unregistered state, and compare schemas and errors with the oracle. |
| Crash/recovery | Interrupt every existing atomic-write, journal, lock, and recovery checkpoint fixture; show prior-or-forward recoverability, no false success, and a clean subsequent retry. |
| Raw-Git interoperability | Exercise raw commit/push and the managed interlock, prior hooks, stolen hooks paths, doctor, uninit, and raw-Git coexistence without `.sd` corruption. |
| Filters/EOL | Compare blob-form and worktree-form reads and writes under autocrlf, `.gitattributes`, custom clean/smudge filters, and relevant large/binary fixtures. |
| Worktrees | Start, switch, refresh, finish, abandon, sparse-materialize, and recover sidequests; verify shared state, origin refs, checkout markers, and cleanup. |
| Rebase/merge | Exercise supported fast-forward, merge, rebase, conflict, continue, abort, and unsupported paths; prove preflight and mutation boundaries. |
| Remotes/auth | Exercise fetch, pull, push, force-with-lease, remote discovery, credential helpers, SSH helpers, auth failures, and secret-safe errors. |
| Hooks/helpers | Prove guard and lifecycle hooks run with the existing arguments exactly once, output is captured in JSON/journal fields, and each integration meets its in-process policy or the approved host boundary above. |
| Platform behavior | Install and exercise the Windows MSI through winget on supported Windows configurations, including upgrade/repair/uninstall, path and lock behavior, and CLI stream/error compatibility. |

Each gate must compare externally observable outputs and durable state, not
internal Rust types. A gate is not passed by matching only a happy-path exit
code.

## Explicit non-goals and deferred items

- SHA-256 Git repositories are deferred. Rust v1 is SHA-1-only and must fail
  before mutation on SHA-256.
- Complete capability and differential acceptance of the selected native
  git2-rs/libgit2 and gix adapter remains open. Library selection alone is not
  a parity claim.
- The signing provider for the Windows MSI is deferred.
- C++ fallback, Node/TypeScript runtime fallback, and Git CLI production
  fallback are not allowed.
- Replacing, weakening, or silently deprecating existing integrations is not a
  v1 shortcut.
- This document does not replace the detailed repository documents or invent
  new `.sd`, DPK, journal, lock, interlock, worktree, filter, merge/rebase,
  remote/auth, CLI, or output semantics.

## Open decisions that block acceptance

The following decisions must be resolved with an owner, a documented design,
and differential evidence before the affected behavior can be accepted:

1. **Git engine acceptance:** prove the selected native adapter's full required
   object, ref, index, worktree, filter, merge/rebase, remote, auth, interlock,
   and SHA-1 capability matrix. The implementation choice does not close those
   remaining acceptance gates.
2. **Integration boundaries:** approve the Rust/API design and security model
   for remaining unsupported helpers, editors, and configured tools. Accepted
   filter and bounded native SSH decisions remain in force. The host-process
   exceptions listed above remain narrow and do not authorize other commands.
   Prove parity for arguments, configuration, output, errors, and mutation
   boundaries for every supported integration. Unproven integrations block
   acceptance of their commands.
3. **Windows release policy:** define the MSI identity, upgrade/repair/uninstall
   behavior, winget metadata, and the deferred signing-provider decision.
   Unsigned-provider status must not be presented as signed release evidence.
4. **Deferred repository formats:** define the later-release acceptance plan for
   SHA-256 without weakening the v1 fail-before-mutation rule.

Until these decisions and the named gates are complete, the Rust product may
ship only as an explicitly scoped test or differential implementation, not as
an accepted replacement for the affected production behavior.
