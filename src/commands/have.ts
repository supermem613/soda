import { ResultSet } from "../domain/ResultSet.js";
import { runCommand } from "../runtime.js";
import { git } from "../git/plumbing.js";
import { readHeadDirect } from "../git/head.js";
import { globToRegex } from "./files.js";
import type { SdGlobalOpts } from "../domain/types.js";

/**
 * sd have [pattern...] — list files synced into the workspace.
 *
 * In SD, this is "what's the head/have rev of each file". For a git-backed
 * workspace, the have-rev is the blob SHA at HEAD for each tracked file.
 */
export function registerHave(globals: SdGlobalOpts) {
  return async (patterns: string[]) => {
    return runCommand("have", globals, async (ctx) => {
      const rs = new ResultSet("have");
      const head = readHeadDirect(ctx.repoRoot);
      if (!head.sha) {
        return rs;
      }
      const r = git(["ls-tree", "-r", head.sha], { cwd: ctx.repoRoot });
      if (r.status !== 0) {
        return rs;
      }
      const regs = patterns.length === 0 ? [/^/] : patterns.map((p) => globToRegex(p.replace(/^\/\/depot\//, "")));
      for (const line of r.stdout.split(/\r?\n/)) {
        if (!line) {
          continue;
        }
        const m = line.match(/^\d+\s+blob\s+([0-9a-f]+)\s+(.+)$/);
        if (!m) {
          continue;
        }
        const blob = m[1];
        const file = m[2];
        if (!regs.some((re) => re.test(file))) {
          continue;
        }
        const depot = `//depot/${file}`;
        rs.addRecord(
          [
            { tag: "depotFile", value: depot },
            { tag: "haveRev", value: blob },
          ],
          `${depot}#${blob.substring(0, 7)} - ${ctx.repoRoot}/${file}`,
        );
      }
      return rs;
    });
  };
}
