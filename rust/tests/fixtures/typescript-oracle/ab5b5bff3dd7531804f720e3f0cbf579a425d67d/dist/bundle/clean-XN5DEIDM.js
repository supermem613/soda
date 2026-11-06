import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  writeArchive
} from "./chunk-QCC7B5UR.js";
import {
  isProtectedCleanPath,
  pruneEmptyDirs,
  runCommand
} from "./chunk-IPXSZ7BA.js";
import {
  pal,
  profileDir
} from "./chunk-EV4QPXXP.js";
import "./chunk-25AFDZPO.js";
import "./chunk-3MS64B5W.js";
import "./chunk-5OFI3CXK.js";
import {
  SodaError
} from "./chunk-4KH43DDD.js";
import "./chunk-AMUQ37X2.js";
import {
  fs
} from "./chunk-3HOS3ZNI.js";
import {
  StructuredResult
} from "./chunk-RV4J47W2.js";
import "./chunk-2XO6535U.js";
import "./chunk-T22NTAT5.js";
import "./chunk-HXGHUAAV.js";

// src/commands/clean.ts
import path from "node:path";
var RECOVERY_MANIFEST_ENTRY = "_CLEAN_RECOVERY.json";
function parsePorcelainZ(raw) {
  const out = [];
  let i = 0;
  while (i + 3 <= raw.length) {
    const xy = raw.substring(i, i + 2);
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
function collectFilesUnder(repoRoot, rel) {
  const abs = path.join(repoRoot, rel);
  let stat;
  try {
    stat = fs.statSync(abs);
  } catch {
    return [];
  }
  if (!stat.isDirectory()) {
    return [rel];
  }
  const out = [];
  for (const name of fs.readdirSync(abs)) {
    out.push(...collectFilesUnder(repoRoot, `${rel}/${name}`));
  }
  return out;
}
function recoveryArchivePath(ctx) {
  const stamp = (/* @__PURE__ */ new Date()).toISOString().replace(/[:.]/g, "-");
  const safeWt = ctx.wtName.replace(/[^\w.-]+/g, "_");
  return path.join(profileDir(ctx.homeDir), "clean-recovery", `clean-${safeWt}-${stamp}.dpk`);
}
function registerClean(globals) {
  return async (cmdOpts) => {
    return runCommand("clean", globals, async (ctx) => {
      const dryRun = !!cmdOpts.n;
      const includeIgnored = !!cmdOpts.x;
      const statusRes = includeIgnored ? pal.index.statusFullWithIgnored(ctx.repoRoot) : pal.index.statusFull(ctx.repoRoot);
      if (statusRes.status !== 0) {
        throw new SodaError({ sdMessage: `soda: cannot enumerate the working tree: ${statusRes.stderr.trim()}` });
      }
      const entries = parsePorcelainZ(statusRes.stdout);
      const files = [];
      const seen = /* @__PURE__ */ new Set();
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
          count: files.length
        });
      }
      if (files.length > 0 && recovery) {
        fs.mkdirSync(path.dirname(recovery), { recursive: true });
        const manifest = {
          version: 1,
          kind: "clean-recovery",
          repoRoot: ctx.repoRoot,
          worktree: ctx.wtName,
          includeIgnored,
          createdAt: (/* @__PURE__ */ new Date()).toISOString(),
          files
        };
        const archiveEntries = [
          { name: RECOVERY_MANIFEST_ENTRY, data: Buffer.from(JSON.stringify(manifest, null, 2), "utf8") },
          ...files.map((rel) => ({ name: rel, sourcePath: path.join(ctx.repoRoot, rel) }))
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
        count: files.length
      });
    });
  };
}
export {
  isProtectedCleanPath,
  registerClean
};
