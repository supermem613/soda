// Canonical repo identity. The sidequest registry and other cross-worktree
// state must decide "is this the same repo?" without depending on the path
// SPELLING. Raw path comparison is fragile: the same repo appears under
// different casings, short/long forms, and worktree commondir spellings on
// different machines, and fs.realpathSync.native is unreachable through the
// hostFs proxy, so a raw compare silently fails to canonicalize and produces
// false-negative identity matches on CI.
//
// Identity is the repo's root-commit SHA, which is independent of the working
// directory and stable across path moves, casing, and short/long spellings.
// An unborn repo (no commits) has no root commit; it falls back to a
// case-normalized hash of the canonical main git dir. That fallback is
// deterministic and never returns a lossy raw path.
import path from "node:path";
import crypto from "node:crypto";
import { fs } from "../platform/hostFs.js";
import { firstCommit } from "../git/plumbing.js";
import { mainGitDir } from "../git/head.js";

declare const repoIdentityBrand: unique symbol;

/** An opaque, path-spelling-independent identity for a repository. */
export type RepoIdentity = string & { readonly [repoIdentityBrand]: "RepoIdentity" };

/**
 * Derive the canonical identity of the repo rooted at `repoRoot`. Primary
 * source is the root-commit SHA. For an unborn repo it falls back to a
 * case-normalized hash of the canonical main git dir. Never returns a
 * non-canonical raw path, so identity never false-negatives on path form.
 */
export function repoIdentity(repoRoot: string): RepoIdentity {
  const sha = firstCommit(repoRoot);
  if (sha && sha.length > 0) {
    return `commit:${sha}` as RepoIdentity;
  }
  const gitDir = mainGitDir(repoRoot);
  let canonical: string;
  try {
    canonical = fs.realpathSync(gitDir);
  } catch {
    canonical = path.resolve(gitDir);
  }
  const key = crypto.createHash("sha1").update(canonical.toLowerCase(), "utf8").digest("hex");
  return `gitdir:${key}` as RepoIdentity;
}

/** True when two identities denote the same repository. */
export function sameRepoIdentity(a: RepoIdentity, b: RepoIdentity): boolean {
  return a === b;
}
