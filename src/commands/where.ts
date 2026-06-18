import { ResultSet } from "../domain/ResultSet.js";
import { resolveFileArg, runCommand, toDepotPath, depotToRepoRel } from "../runtime.js";
import type { SdGlobalOpts } from "../domain/types.js";

/**
 * sd where [file...] — show repo-relative and absolute path mappings.
 *
 * Output is git-native: one record per file as `<repo-relative> <absolute>`.
 * The repo-root containment boundary is still enforced through toDepotPath.
 */
export function registerWhere(globals: SdGlobalOpts) {
  return async (files: string[]) => {
    return runCommand("where", globals, async (ctx) => {
      const rs = new ResultSet("where");
      const args = files.length === 0 ? [process.cwd()] : files;
      for (const f of args) {
        const abs = resolveFileArg(f, ctx);
        const repoRel = depotToRepoRel(toDepotPath(abs, ctx));
        rs.addRecord(
          [
            { tag: "path", value: repoRel },
            { tag: "fullPath", value: abs },
          ],
          `${repoRel} ${abs}`,
        );
      }
      return rs;
    });
  };
}
