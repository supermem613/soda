import os from "node:os";
import path from "node:path";
import { journalDir } from "../journal/paths.js";

export function profileDir(homeDir = os.homedir()): string {
  if (!homeDir) {
    throw new Error("soda: cannot resolve the user profile directory.");
  }
  return path.join(homeDir, ".sd");
}

export function profileConfigPath(homeDir?: string): string {
  return path.join(profileDir(homeDir), "config.json");
}

/**
 * The global sidequest registry: a single source of truth for every sidequest
 * across every repo, so `sd sidequest list|path|abandon` can run from outside any
 * git repo. Lives beside `config.json` under the profile dir. Each entry carries a
 * `repoRoot` backlink so repo-bound operations resolve their origin git store.
 */
export function profileSidequestsRegistryPath(homeDir?: string): string {
  return path.join(profileDir(homeDir), "sidequests.json");
}

/**
 * Default parent dir for new sidequest worktrees: `~/.sd/sidequests/<name>`. Flat
 * and name-keyed, which makes sidequest names globally unique by construction.
 */
export function profileSidequestsRoot(homeDir?: string): string {
  return path.join(profileDir(homeDir), "sidequests");
}

/**
 * Journal dir for commands that run with no repo context (the global sidequest
 * verbs). Repo-bound commands still record under `<repo>/.sd/journal`; this is
 * the home for captures that have no repo to anchor to.
 */
export function profileJournalDir(homeDir?: string): string {
  return journalDir(profileDir(homeDir));
}

export const profileBlackboxDir = profileJournalDir;

export function workspaceConfigPath(workspaceDir: string): string {
  return path.join(workspaceDir, "config.json");
}
