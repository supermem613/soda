// Canonical repo identity. soda decides "is this the same repo clone?" here and
// nowhere else. Identity must satisfy four properties at once:
//   1. Same repo reached by a different path SPELLING (drive-letter casing,
//      short/long form, symlink, "." segments) is ONE identity.
//   2. Two separate CLONES of the same history are DISTINCT.
//   3. Independent of history depth (a shallow clone and a later
//      `git fetch --unshallow` of the same clone keep ONE identity).
//   4. Stable across a repo directory RENAME or MOVE.
//
// A durable per-clone id, minted once into the shared `.sd` workspace, meets all
// four. It is read by CONTENT, so any spelling that reaches the same workspace
// yields the same id (1). Each clone has its own working tree and `.sd`, and
// `git clone` never copies the git-excluded `.sd`, so ids are distinct per clone
// (2). It is not derived from commit history (3). `.sd` lives beside the repo
// and moves with it (4). repoWorkspaceDir resolves the COMMON git dir, so every
// linked worktree of a clone shares one workspace and one id.
//
// The id is minted only when the `.sd` workspace is first created (see
// ensureRepoBootstrapped). soda never silently backfills an existing workspace:
// a workspace without an id fails loud and is repaired by `sd doctor fix`.
import path from "node:path";
import crypto from "node:crypto";
import { fs } from "../platform/hostFs.js";
import { repoWorkspaceDir, ensureDir } from "./paths.js";
import { SodaError } from "../errors.js";

declare const repoIdentityBrand: unique symbol;

/** An opaque, path- and history-independent identity for a repository clone. */
export type RepoIdentity = string & { readonly [repoIdentityBrand]: "RepoIdentity" };

const REPO_ID_FILE = "repo-id";

function readId(file: string): string | null {
  try {
    const raw = fs.readFileSync(file, "utf8").trim();
    return raw.length > 0 ? raw : null;
  } catch {
    return null;
  }
}

function workspaceMissingError(): SodaError {
  return new SodaError({
    sdMessage: "soda: this repository's soda workspace predates repo identity.",
    hint: "Run 'sd doctor fix' to initialize its repo identity.",
  });
}

/**
 * The clone's identity if it has one, or null when the repo has no `.sd`
 * workspace yet (a pristine repo with no soda state). A workspace that EXISTS
 * but carries no id is a stale schema and fails loud; it is never treated as
 * pristine, so read-only callers still surface the drift.
 */
export function tryRepoIdentity(repoRoot: string): RepoIdentity | null {
  const workspaceDir = repoWorkspaceDir(repoRoot);
  const existing = readId(path.join(workspaceDir, REPO_ID_FILE));
  if (existing) {
    return /* SAFETY: asserted as RepoIdentity. */ `repo:${existing}` as RepoIdentity;
  }
  if (fs.existsSync(workspaceDir)) {
    throw workspaceMissingError();
  }
  return null;
}

/**
 * The clone's identity. Fails loud when the repo has no initialized identity, so
 * a stale-schema or uninitialized workspace is repaired via `sd doctor fix`
 * rather than silently mismatched. Mutating sidequest commands bootstrap the
 * workspace (and its id) before calling this.
 */
export function repoIdentity(repoRoot: string): RepoIdentity {
  const identity = tryRepoIdentity(repoRoot);
  if (identity) {
    return identity;
  }
  throw workspaceMissingError();
}

/**
 * Mint the clone's durable id if absent and return it. Called when the `.sd`
 * workspace is created and by `sd doctor fix`. Never overwrites an existing
 * id, and adopts a concurrently-written id on an exclusive-create race.
 */
export function ensureRepoIdentity(repoRoot: string): RepoIdentity {
  const workspaceDir = repoWorkspaceDir(repoRoot);
  const file = path.join(workspaceDir, REPO_ID_FILE);
  const existing = readId(file);
  if (existing) {
    return /* SAFETY: asserted as RepoIdentity. */ `repo:${existing}` as RepoIdentity;
  }
  const minted = crypto.randomUUID();
  ensureDir(workspaceDir);
  try {
    fs.writeFileSync(file, `${minted}\n`, { flag: "wx" });
    return /* SAFETY: asserted as RepoIdentity. */ `repo:${minted}` as RepoIdentity;
  } catch {
    const raced = readId(file);
    if (raced) {
      return /* SAFETY: asserted as RepoIdentity. */ `repo:${raced}` as RepoIdentity;
    }
    throw new SodaError({ sdMessage: `soda: failed to initialize repo identity at ${file}.` });
  }
}

/** True when two identities denote the same repository clone. */
export function sameRepoIdentity(a: RepoIdentity, b: RepoIdentity): boolean {
  return a === b;
}
