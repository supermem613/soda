import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  ensureDir,
  repoWorkspaceDir
} from "./chunk-5OFI3CXK.js";
import {
  SodaError
} from "./chunk-4KH43DDD.js";
import {
  fs
} from "./chunk-3HOS3ZNI.js";

// src/workspace/repoIdentity.ts
import path from "node:path";
import crypto from "node:crypto";
var REPO_ID_FILE = "repo-id";
function readId(file) {
  try {
    const raw = fs.readFileSync(file, "utf8").trim();
    return raw.length > 0 ? raw : null;
  } catch {
    return null;
  }
}
function workspaceMissingError() {
  return new SodaError({
    sdMessage: "soda: this repository's soda workspace predates repo identity.",
    hint: "Run 'sd doctor fix' to initialize its repo identity."
  });
}
function tryRepoIdentity(repoRoot) {
  const workspaceDir = repoWorkspaceDir(repoRoot);
  const existing = readId(path.join(workspaceDir, REPO_ID_FILE));
  if (existing) {
    return (
      /* SAFETY: asserted as RepoIdentity. */
      `repo:${existing}`
    );
  }
  if (fs.existsSync(workspaceDir)) {
    throw workspaceMissingError();
  }
  return null;
}
function repoIdentity(repoRoot) {
  const identity = tryRepoIdentity(repoRoot);
  if (identity) {
    return identity;
  }
  throw workspaceMissingError();
}
function ensureRepoIdentity(repoRoot) {
  const workspaceDir = repoWorkspaceDir(repoRoot);
  const file = path.join(workspaceDir, REPO_ID_FILE);
  const existing = readId(file);
  if (existing) {
    return (
      /* SAFETY: asserted as RepoIdentity. */
      `repo:${existing}`
    );
  }
  const minted = crypto.randomUUID();
  ensureDir(workspaceDir);
  try {
    fs.writeFileSync(file, `${minted}
`, { flag: "wx" });
    return (
      /* SAFETY: asserted as RepoIdentity. */
      `repo:${minted}`
    );
  } catch {
    const raced = readId(file);
    if (raced) {
      return (
        /* SAFETY: asserted as RepoIdentity. */
        `repo:${raced}`
      );
    }
    throw new SodaError({ sdMessage: `soda: failed to initialize repo identity at ${file}.` });
  }
}
function sameRepoIdentity(a, b) {
  return a === b;
}

export {
  tryRepoIdentity,
  repoIdentity,
  ensureRepoIdentity,
  sameRepoIdentity
};
