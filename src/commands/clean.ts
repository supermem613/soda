import path from "node:path";
import { fs } from "../platform/hostFs.js";
import { StructuredResult } from "../domain/StructuredResult.js";
import { runCommand } from "../runtime.js";
import { SodaError } from "../errors.js";
import { pal } from "../git/pal.js";
import { profileDir } from "../config/paths.js";
import { writeArchive, type DpkEntry } from "../pack/zip.js";
import type { SdContext } from "../context.js";
import type { SdGlobalOpts } from "../domain/types.js";

/**
 * sd clean [-n] [-x] — remove untracked files from the working tree, the
 * soda-native stand-in for `git clean -fd` (and `git clean -fdx` with `-x`).
 *
 * Safety contract:
 *  - `.sd/` and `.git/` are never candidates, with or without `-x`. Removing
 *    either would destroy soda's own metadata or the git object store, so the
 *    exclusion is unconditional and enforced by isProtectedCleanPath.
 *  - Every non-dry-run removal is snapshotted to a recovery `.dpk` before any
 *    byte is deleted, so a mistaken clean is always fully recoverable. The
 *    snapshot is a plain DPK archive keyed by repo-relative path.
 *  - `-n` previews the plan (files that would be removed plus the recovery path
 *    that would be written) and touches nothing.
 *
 * Enumeration goes through the PAL: `git status --porcelain=v1 -z` lists
 * untracked (`??`) entries, and `--ignored` adds ignored (`!!`) entries for
 * `-x`. The PAL is the sole git boundary.
 */
type CleanCommandOpts = { n?: boolean; x?: boolean; [key: string]: unknown };

const RECOVERY_MANIFEST_ENTRY = "_CLEAN_RECOVERY.json";

/**
 * True when a repo-relative path is soda- or git-owned and must never be
 * removed by clean. The first path segment is the sole determinant: a file that
 * merely contains `.sd` or `.git` deeper in its path is an ordinary file.
 */
export function isProtectedCleanPath(rel: string): boolean {
  const normalized = rel.split("\\").join("/").replace(/\/+$/, "");
  if (normalized.length === 0) {
    return false;
  }
  const first = normalized.split("/")[0];
  return first === ".sd" || first === ".git";
}

function parsePorcelainZ(raw: string): Array<{ xy: string; rel: string }> {
  const out: Array<{ xy: string; rel: string }> = [];
  let i = 0;
  while (i + 3 <= raw.length) {
    const xy = raw.substring(i, i + 2);
    // raw[i + 2] is the single-space delimiter git writes between XY and path.
    i += 3;
    const nul = raw.indexOf("\0", i);
    if (nul < 0) {
      break;
    }
    out.push({ xy, rel: raw.substring(i, nul).split("\\").join("/") });
    i = nul + 1;
  }
  return out;
}

function collectFilesUnder(repoRoot: string, rel: string): string[] {
  const abs = path.join(repoRoot, rel);
  let stat: { isDirectory(): boolean };
  try {
    stat = fs.statSync(abs);
  } catch {
    return [];
  }
  if (!stat.isDirectory()) {
    return [rel];
  }
  const out: string[] = [];
  for (const name of fs.readdirSync(abs)) {
    out.push(...collectFilesUnder(repoRoot, `${rel}/${name}`));
  }
  return out;
}

function pruneEmptyDirs(repoRoot: string, removed: string[]): void {
  const dirs = new Set<string>();
  for (const rel of removed) {
    let dir = path.posix.dirname(rel.split("\\").join("/"));
    while (dir && dir !== "." && dir !== "/") {
      dirs.add(dir);
      dir = path.posix.dirname(dir);
    }
  }
  // Deepest first so a parent can become empty once its children are gone.
  for (const dir of [...dirs].sort((a, b) => b.length - a.length)) {
    if (isProtectedCleanPath(dir)) {
      continue;
    }
    const abs = path.join(repoRoot, dir);
    try {
      if (fs.existsSync(abs) && fs.readdirSync(abs).length === 0) {
        fs.rmdirSync(abs);
      }
    } catch {
      // Best-effort tidy-up. A non-empty or vanished dir is not a clean failure.
    }
  }
}

function recoveryArchivePath(ctx: SdContext): string {
  const stamp = new Date().toISOString().replace(/[:.]/g, "-");
  const safeWt = ctx.wtName.replace(/[^\w.-]+/g, "_");
  return path.join(profileDir(ctx.homeDir), "clean-recovery", `clean-${safeWt}-${stamp}.dpk`);
}

export function registerClean(globals: SdGlobalOpts) {
  return async (cmdOpts: CleanCommandOpts) => {
    return runCommand("clean", globals, async (ctx) => {
      const dryRun = !!cmdOpts.n;
      const includeIgnored = !!cmdOpts.x;

      const statusRes = includeIgnored
        ? pal.index.statusFullWithIgnored(ctx.repoRoot)
        : pal.index.statusFull(ctx.repoRoot);
      if (statusRes.status !== 0) {
        throw new SodaError({ sdMessage: `soda: cannot enumerate the working tree: ${statusRes.stderr.trim()}` });
      }

      const entries = parsePorcelainZ(statusRes.stdout);
      const files: string[] = [];
      const seen = new Set<string>();
      for (const { xy, rel } of entries) {
        const isUntracked = xy === "??";
        const isIgnored = xy === "!!";
        if (!isUntracked && !(includeIgnored && isIgnored)) {
          continue;
        }
        if (isProtectedCleanPath(rel)) {
          continue;
        }
        for (const file of collectFilesUnder(ctx.repoRoot, rel.replace(/\/+$/, ""))) {
          if (isProtectedCleanPath(file) || seen.has(file)) {
            continue;
          }
          seen.add(file);
          files.push(file);
        }
      }
      files.sort();

      const recovery = files.length > 0 ? recoveryArchivePath(ctx) : null;

      if (dryRun) {
        return new StructuredResult("clean", {
          op: "clean",
          dryRun: true,
          includeIgnored,
          planned: files,
          removed: [],
          recovery,
          count: files.length,
        });
      }

      if (files.length > 0 && recovery) {
        // Snapshot before deleting so nothing is lost irrecoverably.
        fs.mkdirSync(path.dirname(recovery), { recursive: true });
        const manifest = {
          version: 1,
          kind: "clean-recovery",
          repoRoot: ctx.repoRoot,
          worktree: ctx.wtName,
          includeIgnored,
          createdAt: new Date().toISOString(),
          files,
        };
        const archiveEntries: DpkEntry[] = [
          { name: RECOVERY_MANIFEST_ENTRY, data: Buffer.from(JSON.stringify(manifest, null, 2), "utf8") },
          ...files.map((rel) => ({ name: rel, sourcePath: path.join(ctx.repoRoot, rel) })),
        ];
        await writeArchive(recovery, archiveEntries);

        for (const rel of files) {
          fs.rmSync(path.join(ctx.repoRoot, rel), { force: true });
        }
        pruneEmptyDirs(ctx.repoRoot, files);
      }

      return new StructuredResult("clean", {
        op: "clean",
        dryRun: false,
        includeIgnored,
        planned: files,
        removed: files,
        recovery,
        count: files.length,
      });
    });
  };
}
