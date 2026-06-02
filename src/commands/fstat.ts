import fs from "node:fs";
import { ResultSet } from "../domain/ResultSet.js";
import { resolveFileArg, runCommand, toDepotPath, repoRelative } from "../runtime.js";
import { findOpenedFile, readPending } from "../sidecar/pending.js";
import { lookupBlobAt } from "../git/plumbing.js";
import { readHeadDirect } from "../git/head.js";
import type { SdGlobalOpts } from "../domain/types.js";

/**
 * sd fstat <files...> — tagged file metadata.
 *
 * Reports: depotFile, clientFile, headRev (have), action (if opened), type,
 * change (if opened).
 */
export function registerFstat(globals: SdGlobalOpts) {
  return async (files: string[], cmdOpts: { Ro?: boolean }) => {
    return runCommand("fstat", globals, async (ctx) => {
      const pending = readPending(ctx.repoId, ctx.wtName);
      const head = readHeadDirect(ctx.repoRoot);
      const rs = new ResultSet("fstat");

      for (const f of files) {
        const abs = resolveFileArg(f, ctx);
        const depot = toDepotPath(abs, ctx);
        const rel = repoRelative(abs, ctx);
        const opened = findOpenedFile(pending, abs);
        if (cmdOpts.Ro && !opened) {
          continue;
        }
        const headBlob = head.sha ? lookupBlobAt(head.sha, rel, ctx.repoRoot) : null;
        const exists = safeStat(abs);
        const fields = [
          { tag: "depotFile", value: depot },
          { tag: "clientFile", value: `//${ctx.wtName}/${rel}` },
          { tag: "path", value: abs },
          { tag: "headRev", value: headBlob ?? "" },
          { tag: "haveRev", value: opened?.file.haveRev ?? headBlob ?? "" },
          { tag: "fileType", value: opened?.file.type ?? "text" },
          { tag: "fileSize", value: exists?.size ?? 0 },
        ];
        if (opened) {
          fields.push(
            { tag: "action", value: opened.file.action },
            { tag: "change", value: opened.cl },
          );
        }
        rs.add({ fields });
      }
      return rs;
    });
  };
}

function safeStat(p: string): { size: number } | null {
  try {
    const s = fs.statSync(p);
    return { size: s.size };
  } catch {
    return null;
  }
}
