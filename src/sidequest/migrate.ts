import { fs } from "../platform/hostFs.js";
import path from "node:path";

import { pal } from "../git/pal.js";
import { mainGitDir } from "../git/head.js";
import { profileSidequestsRoot } from "../config/paths.js";
import {
  legacyRepoSidequestsPath,
  mutateGlobalSidequests,
  readGlobalSidequests,
  readLegacyRepoSidequests,
} from "../workspace/globalSidequests.js";
import { ensureRepoIdentity } from "../workspace/repoIdentity.js";
import type { LegacySidequestEntry, SidequestEntry } from "../domain/types.js";

/** True when `child` is `parent` or nested under it. Path-only, no fs access. */
function isInside(child: string, parent: string): boolean {
  const rel = path.relative(parent, child);
  return rel === "" || (!rel.startsWith("..") && !path.isAbsolute(rel));
}

/**
 * Relocate a legacy sidequest worktree to the global root `~/.sd/sidequests/<name>`
 * when it is safe to do so, returning the worktree's (possibly unchanged) path.
 * Safety wins over tidiness: never move a worktree that is the current cwd (or
 * contains it), that would clobber an existing target, or whose `git worktree move`
 * fails. In those cases the entry keeps its current on-disk path.
 */
function tryRelocateWorktree(mainRepoRoot: string, entry: LegacySidequestEntry, homeDir: string): string {
  const root = profileSidequestsRoot(homeDir);
  const target = path.join(root, entry.name);
  if (path.resolve(entry.path) === path.resolve(target)) {
    return entry.path;
  }
  const oldExists = fs.existsSync(entry.path);
  const targetExists = fs.existsSync(target);
  // Crash recovery: a prior migration already moved the worktree to the global
  // target but died before recording the new path. Adopt the target rather than
  // re-recording the dead old path (which would orphan the moved worktree).
  if (!oldExists && targetExists) {
    return target;
  }
  // Old path is simply gone (worktree manually removed); nothing to relocate.
  if (!oldExists) {
    return entry.path;
  }
  if (isInside(process.cwd(), entry.path)) {
    return entry.path;
  }
  // An unrelated dir already occupies the target: refuse to clobber it.
  if (targetExists) {
    return entry.path;
  }
  fs.mkdirSync(root, { recursive: true });
  const mv = pal.worktree.move(entry.path, target, mainRepoRoot);
  if (mv.status !== 0) {
    return entry.path;
  }
  return target;
}

function writeJsonAtomic<TUnparsed>(p: string, value: TUnparsed): void {
  const tmp = `${p}.tmp.${process.pid}.${Date.now()}`;
  fs.writeFileSync(tmp, JSON.stringify(value, null, 2) + "\n", "utf8");
  fs.renameSync(tmp, p);
}

/**
 * One-shot, lazy migration of a repo's legacy v1 per-repo sidequest registry
 * (`<repo>/.sd/sidequests.json`) into the single global registry. Adds the
 * `repoRoot` backlink, relocates worktrees to the global root when safe, then
 * retires the legacy file. A name already present globally (a cross-repo clash) is
 * left in the legacy file rather than silently overwritten, so nothing is lost.
 * Idempotent: absent legacy file = no-op.
 *
 * `homeDir` is threaded from the calling context rather than read from
 * `os.homedir()` so migration writes the same global registry the surrounding
 * command reads. Without it the two could diverge under a redirected home.
 */
export async function migrateRepoSidequests(repoRoot: string, workspaceDir: string, homeDir: string): Promise<void> {
  const legacy = readLegacyRepoSidequests(workspaceDir);
  if (!legacy) {
    return;
  }
  const mainRepoRoot = path.dirname(mainGitDir(repoRoot));
  // Every sidequest registry write must carry the origin repo's canonical
  // identity, the value `sd sidequest` matches on. A legacy per-repo entry
  // predates that field, so mint or read it here and stamp each folded entry;
  // otherwise the migrated sidequest would be invisible to resolution until a
  // later `sd doctor fix`.
  const identity = String(ensureRepoIdentity(mainRepoRoot));
  const existing = readGlobalSidequests(homeDir).sidequests;

  const folded: Record<string, SidequestEntry> = {};
  const remaining: Record<string, LegacySidequestEntry> = {};
  for (const [name, e] of Object.entries(legacy)) {
    if (existing[name]) {
      remaining[name] = e;
      continue;
    }
    const relocatedPath = tryRelocateWorktree(mainRepoRoot, e, homeDir);
    folded[name] = { ...e, repoRoot: mainRepoRoot, repoIdentity: identity, path: relocatedPath };
  }

  if (Object.keys(folded).length > 0) {
    await mutateGlobalSidequests(homeDir, (g) => {
      for (const [name, entry] of Object.entries(folded)) {
        if (g.sidequests[name]) {
          // Lost a race to another migrator: keep it in the legacy file.
          remaining[name] = legacy[name];
        } else {
          g.sidequests[name] = entry;
        }
      }
    });
  }

  const legacyPath = legacyRepoSidequestsPath(workspaceDir);
  if (Object.keys(remaining).length === 0) {
    fs.rmSync(legacyPath, { force: true });
  } else {
    writeJsonAtomic(legacyPath, { version: 1, sidequests: remaining });
  }
}
