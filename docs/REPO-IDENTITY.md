# Repo identity

The native source of truth is `repo_identity`, `try_repo_identity`, and
`same_repo_identity` in `src/workspace_init.rs`.

## Contract

- The durable per-clone identity is stored in `.sd/repo-id` as a raw UUID.
- The legacy `repo:<uuid>` representation remains compatible: UUID values are
  compared by parsing them, so the raw and prefixed forms identify the same
  clone. Reading a legacy value does not rewrite it.
- Values that are not UUIDs are opaque and compare by exact equality.
- `repo_identity` reads the identity and fails loudly if it is missing.
  `try_repo_identity` supports read-only callers that may encounter a pristine
  repo; an existing workspace with no identity is still an error, not pristine.
- Use `same_repo_identity` for identity comparison. Foreign identities remain
  isolated; repositories are not unioned on `repoRoot` alone.

The id satisfies these properties at once:

| Property | Why it holds |
| --- | --- |
| Same repo, different path spelling (casing, short/long, symlink, `.`) → one identity | The id is read by content; any spelling that reaches the same `.sd` returns the same id. |
| Same clone, including its linked worktrees → one identity | Linked worktrees share the clone's `.sd` workspace and read the same id. |
| Two clones of the same history → distinct | Each clone has its own working tree and `.sd`; `git clone` never copies the git-excluded `.sd`, so each clone mints its own id. |
| Independent of history depth (shallow vs full) | The id is not derived from commit history. |
| Stable across a repo rename/move | `.sd` lives beside the repo and moves with it; the registry also persists the id on each sidequest entry. |

Workspace resolution uses the common Git directory, so every linked worktree of
a clone shares one `.sd` and one id.

## Workspace filesystem invariants

`.sd` is private implementation state next to `.git`. Soda keeps three
filesystem invariants and no more:

1. **Local git exclude** — `/.sd/` is listed in the clone's `.git/info/exclude`
   (not the shared `.gitignore`), so collaborators are not forced to adopt soda.
   Linked worktrees use the common Git directory's `info/exclude`, including
   doctor audit and repair, rather than private worktree metadata.
2. **Windows Hidden on the root only** — on Windows, the real `.sd` directory
   gets `FILE_ATTRIBUTE_HIDDEN`, matching git's top-level `.git` hide behavior.
   Contents are not recursively marked; SYSTEM is never set; Hidden is never
   auto-cleared.
3. **Permissions follow the process umask** — soda does not force `0700` or
   rewrite ACLs. Mode-bit equality with `.git` is not a goal.

`workspace_fs_parity_check` and `workspace_init::initialize_or_adopt` apply (1)
and (2) during adoption and `sd doctor fix`. `sd doctor` reports residual drift
as `workspace-fs-parity`.

## Why not the root-commit SHA or a raw path

A root-commit SHA would merge two clones of the same history and is unreliable
in shallow clones. A raw repository path is not a durable clone identity.
Identity comes from the stored UUID; matching repository roots alone never
unions otherwise distinct or foreign identities.

## Failing loud, not migrating

soda does not write half-working migrations for schema/state changes. A workspace
created before the identity schema has no `.sd/repo-id`; instead of a silent
backfill, `repo_identity` fails loudly. Reading a legacy prefixed UUID also
leaves the stored representation unchanged.

- `sd doctor` reports a `repo-identity` check failure when `.sd` exists without an
  id.
- `sd doctor fix` is the explicit repair path for a missing id.
