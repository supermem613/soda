# Repo identity

soda decides "is this the same repo clone?" in one place: `repoIdentity(repoRoot)`
in `src/workspace/repoIdentity.ts`. Nothing else may compare repositories.

## Contract

- Identity is a durable per-clone id (`repo:<uuid>`) stored in the clone's shared
  `.sd` workspace at `.sd/repo-id`.
- It is minted once, when the `.sd` workspace is first created (see
  `ensureRepoBootstrapped`). soda never silently backfills an existing workspace.
- `repoIdentity(repoRoot)` reads the id and FAILS LOUD if it is missing.
- `tryRepoIdentity(repoRoot)` returns `null` only for a pristine repo with no
  `.sd` workspace; a workspace that exists but has no id still fails loud (it is
  stale schema, not pristine). Read-only scoping (list, diagnose, recovery) uses
  this form.
- Compare identities only with `sameRepoIdentity(a, b)`.

The id satisfies four properties at once:

| Property | Why it holds |
| --- | --- |
| Same repo, different path spelling (casing, short/long, symlink, `.`) → one identity | The id is read by content; any spelling that reaches the same `.sd` returns the same id. |
| Two clones of the same history → distinct | Each clone has its own working tree and `.sd`; `git clone` never copies the git-excluded `.sd`, so each clone mints its own id. |
| Independent of history depth (shallow vs full) | The id is not derived from commit history. |
| Stable across a repo rename/move | `.sd` lives beside the repo and moves with it; the registry also persists the id on each sidequest entry. |

`repoWorkspaceDir` resolves the COMMON git dir, so every linked worktree of a
clone shares one `.sd` and one id.

## Workspace filesystem invariants

`.sd` is private implementation state next to `.git`. Soda keeps three
filesystem invariants and no more:

1. **Local git exclude** — `/.sd/` is listed in the clone's `.git/info/exclude`
   (not the shared `.gitignore`), so collaborators are not forced to adopt soda.
2. **Windows Hidden on the root only** — on Windows, the real `.sd` directory
   gets `FILE_ATTRIBUTE_HIDDEN`, matching git's top-level `.git` hide behavior.
   Contents are not recursively marked; SYSTEM is never set; Hidden is never
   auto-cleared.
3. **Permissions follow the process umask** — soda does not force `0700` or
   rewrite ACLs. Mode-bit equality with `.git` is not a goal.

`ensureWorkspaceFsParity` applies (1) and (2) during `initializeOrAdopt` and
`sd doctor fix`. `sd doctor` reports residual drift as `workspace-fs-parity`.

## Why not the root-commit SHA or a raw path

An earlier attempt used the root-commit SHA. It wrongly merged two clones of the
same history and drifted on shallow clones (the shallow boundary is not the true
root). The original `samePath` used a raw path compare whose `fs.realpathSync.native`
canonicalization is unreachable through the hostFs proxy (the proxy binds every
function on access, dropping `.native`), so it silently degraded to
`path.resolve(a) === path.resolve(b)` and false-negatived on the Windows CI
runner. A durable per-clone id avoids all of these.

## Failing loud, not migrating

soda does not write half-working migrations for schema/state changes. A workspace
created before the identity schema has no `.sd/repo-id`; instead of a silent
backfill, `repoIdentity` fails loud with a hint to run `sd doctor fix`.

- `sd doctor` reports a `repo-identity` check failure when `.sd` exists without an
  id.
- `sd doctor fix` mints the id via `ensureRepoIdentity`.

## Lint rule

The oxlint soda-bans plugin bans `fs.realpathSync.native` and `realpathSync` calls
across `src/`, with an override only for `src/workspace/repoIdentity.ts`. This
prevents new code from reintroducing path- or realpath-based identity.
