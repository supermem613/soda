import fs from "node:fs";
import path from "node:path";
import { ResultSet } from "../domain/ResultSet.js";
import { runCommand, toDepotPath } from "../runtime.js";
import { readPending } from "../sidecar/pending.js";
import { git } from "../git/plumbing.js";
import { readHeadDirect } from "../git/head.js";
import type { SdGlobalOpts } from "../domain/types.js";

/**
 * sd status — show files modified on disk that are not yet opened.
 * MVP scope: enumerate workspace files vs HEAD via `git status --porcelain`
 * and report any not already in the sidecar.
 */
export function registerStatus(globals: SdGlobalOpts) {
  return async () => {
    return runCommand("status", globals, async (ctx) => {
      const rs = new ResultSet("status");
      const head = readHeadDirect(ctx.repoRoot);
      if (!head.sha) {
        rs.addRecord([{ tag: "info", value: "unborn HEAD" }], "(unborn HEAD; no status)");
        return rs;
      }

      const pending = readPending(ctx.repoId, ctx.wtName);
      const opened = new Set<string>();
      for (const ch of Object.values(pending.changelists)) {
        for (const f of ch.files) {
          opened.add(normalize(f.workspacePath));
        }
      }

      const r = git(["status", "--porcelain=v1", "--untracked-files=normal"], { cwd: ctx.repoRoot });
      if (r.status !== 0) {
        rs.addRecord([{ tag: "error", value: r.stderr.trim() }], `git status failed: ${r.stderr.trim()}`);
        return rs;
      }

      for (const line of r.stdout.split(/\r?\n/)) {
        if (!line) {
          continue;
        }
        const code = line.substring(0, 2);
        const file = line.substring(3).trim();
        const abs = path.resolve(ctx.repoRoot, file);
        if (opened.has(normalize(abs))) {
          continue;
        }
        const action = mapStatus(code);
        if (!action) {
          continue;
        }
        const depot = toDepotPath(abs, ctx);
        rs.addRecord(
          [
            { tag: "depotFile", value: depot },
            { tag: "suggestedAction", value: action },
          ],
          `${depot} - reconcile to ${action}`,
        );
      }
      return rs;
    });
  };
}

function normalize(p: string): string {
  const c = p.split("\\").join("/");
  return process.platform === "win32" ? c.toLowerCase() : c;
}

function mapStatus(code: string): string | null {
  if (code === "??") {
    return "add";
  }
  if (code.includes("M")) {
    return "edit";
  }
  if (code.includes("D")) {
    return "delete";
  }
  return null;
}

void fs;
