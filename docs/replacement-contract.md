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
- [Rust command contract catalog](../rust/src/command_contract_catalog.json)

Rust v1 is a replacement implementation, not a reduced product. Existing
supported behavior remains in scope unless this contract explicitly marks it
deferred. Any behavior that is not implemented or proven compatible must fail
before mutation with an explicit diagnostic.

## Runtime invariants

- The shipped product is Rust-only. It has no TypeScript or Node runtime
  dependency, and it has no C++ fallback.
- Product behavior has no general-purpose child-process fallback. Approved
  host boundaries are the existing Git guard and lifecycle hook executor, the
  `sd update` runner's fixed `sd sync` and `npm run build` commands in the main
  Soda checkout, configured HTTPS Git credential helpers, the Soda-owned
  `sd vdiff --__vdiff-worker`, and the review browser launcher. The VDiff
  worker starts no descendants. Browser launch is a separate boundary owned by
  the parent Soda process. These exceptions do not permit arbitrary commands,
  Git CLI fallback, or additional helper processes.
- The retired TypeScript implementation is historical evidence only. It is not
  built, tested, or shipped. There is no production TypeScript fallback and no
  production Git CLI fallback.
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

## Durable state and recovery contracts

Rust v1 reads existing `.sd` state in place without a runtime-switch migration.
Retiring the prior implementation requires no conversion, schema change,
archive rename, registry relocation, or new migration transaction. Existing
doctor and historical migration rules remain unchanged. Rust preserves store scope, path ownership,
version fields, current-only or doctor-fix policies, lock domains,
classification, and the refusal of unregistered durable writes. Legacy,
future, mixed, unreadable, or otherwise unsupported state is reported
explicitly; it is not silently interpreted as current state.

Normal edits preserve semantic fields, IDs, paths, payload bytes, and relevant
modes. Read-only store inspection preserves source bytes. JSON whitespace and
property order are not part of this contract.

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

The Git engine is an unresolved implementation choice between git2-rs/libgit2
and gix. Neither choice is claimed to provide complete Soda parity by itself.
The selected engine must implement the required behavior in-process and pass
the differential gates before acceptance.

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
behavior, and exactly-once rules. Strict TypeScript parity approves one narrow
host-process exception for repository guard and lifecycle hook files: the
core-owned executor may invoke `pre-commit`, `reference-transaction`,
`pre-push`, `post-merge`, and `post-checkout` through Git's shell resolution
on Windows, or directly on other platforms. This exception is not a general
command-runner API and does not permit product-wide child-process fallbacks.

If feasibility, security, or parity is unproven for any integration, the
integration remains an open acceptance decision below. Until resolved, the
affected operation must refuse before mutation with an explicit unsupported
integration error. It must not silently deprecate hooks, filters, credential
helpers, SSH helpers, editors, browsers, or configured tools.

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

## Acceptance gates

Checked-in Rust fixtures and documented product contracts are the acceptance
evidence. Historical differential results are archived outside the active
build. Acceptance requires the observable contract with no child-process
dependency outside the explicitly scoped exceptions.

Acceptance requires evidence from the existing contract suites plus focused
Rust fixtures for each gate:

| Gate | Required evidence |
| --- | --- |
| One reversible local mutation | Perform one supported local mutation, record the expected JSON/state/journal result, undo it, redo it, and prove the final worktree and durable state match the starting state. |
| State compatibility | Prove Rust production state IO in place, including payload restoration and read-only byte preservation. Preserve existing legacy and error policies without adding a runtime-switch migration. |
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
- The git2-rs/libgit2 versus gix engine choice is deferred until the capability
  and differential evidence is complete. Neither is a parity claim.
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

1. **Git engine:** select git2-rs/libgit2 or gix after proving the full required
   object, ref, index, worktree, filter, merge/rebase, remote, auth, interlock,
   and SHA-1 capability matrix. Until then, no engine is the accepted default.
2. **Integration boundaries:** approve the Rust/API design and security model
   for filters, SSH helpers, editors, and configured tools. The host-process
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
