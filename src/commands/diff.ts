import fs from "node:fs";
import path from "node:path";
import os from "node:os";
import { ResultSet } from "../domain/ResultSet.js";
import { resolveFileArg, runCommand, toDepotPath } from "../runtime.js";
import { fileNotOpened } from "../errors.js";
import { findOpenedFile, readPending } from "../sidecar/pending.js";
import { catBlob, git } from "../git/plumbing.js";
import type { SdGlobalOpts } from "../domain/types.js";

/**
 * sd diff [file...] — show diff between have-rev and workspace.
 *
 * MVP: only operates on opened files. With no args, diffs all opened files
 * in any CL. Underlying engine: `git diff --no-index` against a tempfile
 * holding the have-rev blob.
 */
export function registerDiff(globals: SdGlobalOpts) {
  return async (files: string[]) => {
    return runCommand("diff", globals, async (ctx) => {
      const pending = readPending(ctx.repoId, ctx.wtName);
      const rs = new ResultSet("diff");

      const targets: { abs: string; depot: string; haveRev: string; action: string }[] = [];

      if (files.length === 0) {
        for (const ch of Object.values(pending.changelists)) {
          for (const f of ch.files) {
            targets.push({
              abs: f.workspacePath,
              depot: f.depotPath,
              haveRev: f.haveRev,
              action: f.action,
            });
          }
        }
      } else {
        for (const f of files) {
          const abs = resolveFileArg(f, ctx);
          const found = findOpenedFile(pending, abs);
          if (!found) {
            throw fileNotOpened(toDepotPath(abs, ctx));
          }
          targets.push({
            abs,
            depot: found.file.depotPath,
            haveRev: found.file.haveRev,
            action: found.file.action,
          });
        }
      }

      const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), "soda-diff-"));
      try {
        for (const t of targets) {
          const header = `==== ${t.depot}#have - ${t.abs} ====\n`;
          let body = "";
          if (t.action === "add") {
            const workspaceExists = fs.existsSync(t.abs);
            const cur = workspaceExists ? fs.readFileSync(t.abs, "utf8") : "";
            body = cur.split(/\r?\n/).map((l) => `> ${l}`).join("\n");
          } else if (t.action === "delete") {
            if (t.haveRev && t.haveRev !== "0") {
              const old = catBlob(t.haveRev, ctx.repoRoot).toString("utf8");
              body = old.split(/\r?\n/).map((l) => `< ${l}`).join("\n");
            }
          } else {
            // edit / branch / integrate
            if (t.haveRev && t.haveRev !== "0") {
              const oldPath = path.join(tmpDir, `have-${path.basename(t.abs)}`);
              fs.writeFileSync(oldPath, catBlob(t.haveRev, ctx.repoRoot));
              const r = git(
                ["diff", "--no-index", "--no-color", "--", oldPath, t.abs],
                { cwd: ctx.repoRoot },
              );
              body = r.stdout;
            } else {
              body = `(no have-revision; opened-for-edit without baseline)`;
            }
          }
          rs.addRecord(
            [
              { tag: "depotFile", value: t.depot },
              { tag: "action", value: t.action },
              { tag: "diff", value: body },
            ],
            header + body,
          );
        }
      } finally {
        fs.rmSync(tmpDir, { recursive: true, force: true });
      }
      return rs;
    });
  };
}
