# Repo identity

soda decides "is this the same repo?" in one place: `repoIdentity(repoRoot)` in
`src/workspace/repoIdentity.ts`. Nothing else may compare repositories.

## Contract

- `repoIdentity(repoRoot)` returns a branded `RepoIdentity` string.
- Primary identity is the repo root-commit SHA (`commit:<sha>`). It is
  independent of the working directory and stable across path moves, casing, and
  short/long path spellings.
- An unborn repo (no commits) falls back to a case-normalized hash of the
  canonical main git dir (`gitdir:<hash>`). The fallback never returns a raw,
  non-canonical path.
- Compare identities only with `sameRepoIdentity(a, b)`.

## Why

Repositories appear under different path spellings on different machines: drive
letter casing, short vs long forms, and worktree commondir spellings. Comparing
raw paths therefore false-negatives. The old `samePath` helper tried to
canonicalize with `fs.realpathSync.native`, but that member is unreachable
through the hostFs proxy (the proxy binds every function on access, which drops
the `.native` property), so it silently degraded to
`path.resolve(a) === path.resolve(b)`. That never normalizes case or short/long
forms, so `sd sidequest refresh` reported `no such sidequest` on the Windows CI
runner while passing locally. Root-commit SHA identity removes the path
dependency entirely.

## Lint rule

`eslint.config.js` bans `fs.realpathSync.native` and `realpathSync` calls across
`src/`, with an override permitting them only in
`src/workspace/repoIdentity.ts` (the unborn-repo fallback). This prevents new
code from reintroducing path-based or realpath-based identity.

## Migration

`SidequestEntry` carries an optional `repoIdentity` field. `sd sidequest start`
stores it. Legacy entries written before the field are backfilled during
`migrateRepoSidequests`, and any entry still missing it has its identity derived
from its `repoRoot` backlink at comparison time. The sidequest registry and
`recoveryScan` both scope by identity, never by raw path.