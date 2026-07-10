# Schema migrations

Durable soda state is registry-owned. The registry lives in
`src/workspace/persistentStores.ts` and gives every soda-owned persisted surface
an explicit policy before code may read, write, repair, prune, or migrate it.

## Contract

- Every registered persistent store carries a descriptor with its scope, path
  kind, schema marker, criticality, classification, read policy, lock domain, and
  doctor action.
- Normal commands do not silently migrate durable state. If a critical store is
  legacy, mixed, future, or unreadable, the command fails loudly.
- Plain `sd doctor` reports schema drift without rewriting bytes.
- `sd doctor --fix` is the only command that may run registry-owned migrations.
- Future-version state requires a newer soda. Soda must never guess how to read
  state written by a newer schema.

## Descriptor fields

| Field | Meaning |
| --- | --- |
| `id` | Stable store identifier used by tests, doctor records, and code gates. |
| `scope` | `profile`, `workspace`, `worktree`, or `external`. |
| `pathKind` | Shape of the persisted surface, such as JSON file, directory, archive, or external artifact. |
| `schemaField` | JSON field that carries the schema marker, or `null` for opaque stores. |
| `currentVersion` | Version this soda writes, or `null` for opaque stores. |
| `minReadableVersion` | Oldest version normal commands may read. Doctor-owned stores usually set this to the current version so legacy reads fail loud. |
| `minWritableVersion` | Oldest version this soda may update. |
| `criticality` | Impact if the store is lost or misread. |
| `classification` | Lifecycle class, described below. |
| `readPolicy` | Whether normal reads require current state, use doctor migration, are best-effort, or treat the store as opaque. |
| `lockDomain` | Lock or coordination domain that protects writes. |
| `doctorAction` | Doctor behavior: migrate, repair, rebuild, prune, manual, or none. |

## Classifications

| Classification | Meaning |
| --- | --- |
| `durable` | User or workflow state that must survive and must never be dropped silently. |
| `derived-discardable` | Rebuildable cache, report, or diagnostic state that can be pruned or recreated deliberately. |
| `append-only-log` | Journal-like history retained for audit and recovery value. |
| `ephemeral` | Transient coordination state such as guards and scratch artifacts. |
| `retired` | Old schema markers that stay registered so doctor can recognize them deliberately. |

## Registered store inventory

| Scope | Store ids |
| --- | --- |
| Profile | `profile-config`, `profile-sidequests-registry`, `profile-sidequest-root`, `profile-journal`, `profile-perf-reports`, `profile-vdiff-browser-profile` |
| Workspace | `workspace-config`, `workspace-meta`, `workspace-repo-identity`, `workspace-counter`, `workspace-streams`, `workspace-resolution-cache`, `workspace-git-hooks`, `workspace-git-exclude`, `workspace-shelves`, `workspace-journal`, `workspace-worktrees-root`, `workspace-legacy-sidequests-marker`, `workspace-dev-perf-toggle`, `workspace-perf-reports`, `workspace-vdiff-server-state`, `workspace-vdiff-diagnostics` |
| Journal and undo | `journal-undo-history`, `journal-undo-snapshots` |
| Worktree | `worktree-pending`, `worktree-state-cache`, `worktree-conflicts`, `worktree-merge-transaction`, `worktree-carry-journal`, `worktree-carry-guard`, `worktree-submit-atomic`, `worktree-scratch-index` |
| External artifacts | `external-state-archive`, `external-journal-archive`, `external-pack-archive`, `external-vdiff-html` |

This table is enforced by
`test/unit/schemaRegistry.test.ts`. Additions to persisted soda state must update
the registry and the inventory test in the same change.

## Current doctor-owned migrations

The current automatic migrations are:

| Store | Legacy marker | Current marker | Doctor action |
| --- | --- | --- | --- |
| `workspace-streams` | `version: 1` or `version: 2` | `schemaVersion: 4` | `sd doctor --fix` rewrites legacy stream state through the streams migrator. |
| `worktree-conflicts` | `version: 1` or `version: 2` | `version: 3` | `sd doctor --fix` preserves records and stamps the current conflict schema. |
| `workspace-resolution-cache` | `version: 1` bare hash keys | `version: 2` namespaced keys | `sd doctor --fix` rewrites bare keys to `file:<hash>`. |
| `worktree-pending` | `version: 1` | `version: 2` | `sd doctor --fix` preserves pending changelists and initializes `chunkOwnership`. |

Plain `sd doctor` reports these stores when they are legacy, future, mixed, or
unreadable. `sd doctor --fix` migrates only the legacy and mixed cases that have
a descriptor migrator. Unreadable state remains unresolved for manual repair.

## Additional pending-state schema contract

| Store | Current marker | Policy |
| --- | --- | --- |
| `worktree-pending` | `version: 2` | Pending changelists may carry the optional `chunkOwnership` overlay. Doctor treats version 2 as current and reports future, corrupt, or unreadable pending state as unresolved instead of inventing replacement bytes. |

## Explicit non-migration policies

Not every persisted surface should have an automatic migrator.

- Sidequest state is already versioned in the profile registry. The sidequest
  root is an opaque directory because worktree contents are owned by git and the
  sidequest lifecycle.
- Journals are append-only logs. Journal records carry their own event schema,
  and export/import archives carry a manifest version, so doctor does not rewrite
  historical records in place.
- Undo history is versioned JSON, while undo snapshots are opaque durable
  directories.
- Repo metadata and repo identity are repaired by existing doctor checks, not by
  schema migration.
- Perf reports, vdiff server state, and `.sd-vdiff-*.json` or `.log` diagnostics
  are derived-discardable. Doctor may prune or rebuild them, but normal commands
  must not treat them as critical user work.
- The persistent vdiff browser profile is user-scoped durable state. It is opaque
  because Chromium owns the profile layout.
- `sd pack`, `sd journal export`, `sd recovery export`, and `sd vdiff --html`
  write user-selected external artifacts. They are registered so the inventory is
  complete, but doctor cannot discover or mutate arbitrary output paths.
- `.git/info/exclude` is managed git metadata. It is registered because soda
  appends `/.sd/`, but repair is handled by the existing doctor git interlock
  checks.
- Lock files, proper-lockfile sidecars, and atomic temp or backup artifacts are
  coordination state used by writers. They are not durable user workflow state,
  so doctor does not treat them as migratable stores and normal commands should
  not depend on their contents beyond the lock protocol.

## Version skew policy

| Status | Behavior |
| --- | --- |
| Current | Normal commands proceed. |
| Legacy | Normal commands fail loudly. Doctor performs the explicit migration when one exists. |
| Mixed | Normal commands fail loudly. Doctor normalizes when a migrator exists, otherwise the operator repairs manually. |
| Future | Normal commands fail loudly and require a newer soda. |
| Unreadable or corrupt | Restore from backup or repair manually. Soda never invents replacement bytes for user-owned durable state. |

## Backup and rollback

Doctor migrations rewrite one store at a time through the store's existing atomic
writer and lock domain. If a migration cannot complete cleanly, `sd doctor --fix`
reports the store as unresolved instead of pretending it was repaired.

## Adding the next store or migration

1. Add or update the descriptor in `src/workspace/persistentStores.ts`.
2. Classify the store and set its read policy and doctor action.
3. Add or reuse an inspector in `src/workspace/schemaRegistry.ts`.
4. Add a migrator only when doctor can safely rewrite the store.
5. Add inventory and behavior tests before changing product code.
6. Update this document when the contract, inventory, or migration set changes.
