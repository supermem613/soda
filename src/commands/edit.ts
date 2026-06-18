import path from "node:path";
import fs from "node:fs";
import { ResultSet } from "../domain/ResultSet.js";
import { assertNotSymlink, depotToRepoRel, fileExists, resolveFileArg, runCommand, toDepotPath, repoRelative } from "../runtime.js";
import { fileAlreadyOpened, invalidPendingClName, SodaError } from "../errors.js";
import { ensureChangelist, findOpenedFile, mutatePending } from "../sidecar/pending.js";
import { lookupBlobAt } from "../git/plumbing.js";
import { readHeadDirect } from "../git/head.js";
import { DEFAULT_CL, isValidPendingClName } from "../domain/types.js";
import type { SdGlobalOpts } from "../domain/types.js";

/**
 * sd edit [-c <cl>] file... — mark file(s) for edit. Adds to sidecar
 * pending.json under the named CL (or default). Does NOT touch git index.
 *
 * Differs from sd in one detail: SD makes the file writable. We don't
 * manipulate the filesystem permission bits because that fights with
 * editors/IDEs that already keep files writable. The intent ("opened for
 * edit") is sidecar-tracked only.
 */
export function registerEdit(globals: SdGlobalOpts) {
  return async (files: string[], cmdOpts: { c?: string }) => {
    return runCommand("edit", globals, async (ctx) => {
      const cl = cmdOpts.c ?? DEFAULT_CL;
      if (!isValidPendingClName(cl)) {
        throw invalidPendingClName(cl);
      }
      const rs = new ResultSet("edit");
      const head = readHeadDirect(ctx.repoRoot);

      await mutatePending(ctx.repoId, ctx.wtName, (state) => {
        ensureChangelist(state, cl);
        for (const f of files) {
          const abs = resolveFileArg(f, ctx);
          const depot = toDepotPath(abs, ctx);

          const existing = findOpenedFile(state, abs);
          if (existing) {
            // Auto-promote: an auto-discovered entry is just "the file is
            // modified, mirrored from git status". An explicit sd edit -c
            // <cl> means "I want this in CL <cl>", so move + clear auto.
            // Same-CL same-action explicit edit just clears auto so the
            // entry survives git restore.
            if (existing.file.auto) {
              if (existing.cl !== cl) {
                const src = state.changelists[existing.cl];
                src.files = src.files.filter((f) => f !== existing.file);
                src.updatedAt = new Date().toISOString();
                ensureChangelist(state, cl);
              }
              existing.file.action = "edit";
              existing.file.auto = false;
              existing.file.openedAt = new Date().toISOString();
              if (!state.changelists[cl].files.includes(existing.file)) {
                state.changelists[cl].files.push(existing.file);
              }
              state.changelists[cl].updatedAt = new Date().toISOString();
              rs.addRecord(
                [
                  { tag: "path", value: depotToRepoRel(depot) },
                  { tag: "action", value: "edit" },
                  { tag: "cl", value: cl },
                ],
                `${depot}#${existing.file.haveRev === "0" ? 1 : "head"} - opened for edit`,
              );
              continue;
            }
            if (existing.cl === cl && existing.file.action === "edit") {
              rs.addRecord(
                [{ tag: "info", value: `${depot} - currently opened for edit` }],
                `${depot} - currently opened for edit`,
              );
              continue;
            }
            throw fileAlreadyOpened(depotToRepoRel(depot), existing.file.action, existing.cl);
          }

          if (!fileExists(abs)) {
            throw new SodaError({ sdMessage: `${depot} - no such file(s).` });
          }
          assertNotSymlink(abs, depot);

          const rel = repoRelative(abs, ctx);
          const haveRev = head.sha ? (lookupBlobAt(head.sha, rel, ctx.repoRoot) ?? "0") : "0";

          state.changelists[cl].files.push({
            workspacePath: abs,
            depotPath: depot,
            action: "edit",
            type: detectFileType(abs),
            haveRev,
            openedAt: new Date().toISOString(),
          });
          state.changelists[cl].updatedAt = new Date().toISOString();

          rs.addRecord(
            [
              { tag: "path", value: depotToRepoRel(depot) },
              { tag: "action", value: "edit" },
              { tag: "cl", value: cl },
            ],
            `${depot}#${haveRev === "0" ? 1 : "head"} - opened for edit`,
          );
        }
      });
      return rs;
    });
  };
}

export function detectFileType(absPath: string): string {
  try {
    const buf = fs.readFileSync(absPath);
    return isBinary(buf) ? "binary" : "text";
  } catch {
    const ext = path.extname(absPath).toLowerCase();
    if (BINARY_EXT.has(ext)) {
      return "binary";
    }
    return "text";
  }
}

const BINARY_EXT = new Set([
  ".png",
  ".jpg",
  ".jpeg",
  ".gif",
  ".bmp",
  ".ico",
  ".tif",
  ".tiff",
  ".webp",
  ".pdf",
  ".zip",
  ".tar",
  ".gz",
  ".7z",
  ".rar",
  ".exe",
  ".dll",
  ".so",
  ".dylib",
  ".lib",
  ".obj",
  ".o",
  ".class",
  ".jar",
  ".wasm",
  ".mp3",
  ".mp4",
  ".mov",
  ".avi",
  ".webm",
  ".woff",
  ".woff2",
  ".ttf",
  ".otf",
  ".eot",
  ".dpk",
]);

/**
 * Cheap binary sniffer: NUL byte in first 8KB → binary. Same heuristic
 * git uses internally.
 */
function isBinary(buf: Buffer): boolean {
  const limit = Math.min(buf.length, 8192);
  for (let i = 0; i < limit; i++) {
    if (buf[i] === 0) {
      return true;
    }
  }
  return false;
}
