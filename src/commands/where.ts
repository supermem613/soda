import { ResultSet } from "../domain/ResultSet.js";
import { resolveFileArg, runCommand, toDepotPath, repoRelative } from "../runtime.js";
import type { SdGlobalOpts } from "../domain/types.js";

/**
 * sd where [file...] — show depot/client/local mappings.
 *
 * Output (SD text): one record per file like:
 *   //depot/path/to/file.cpp //wtName/path/to/file.cpp /abs/path/to/file.cpp
 */
export function registerWhere(globals: SdGlobalOpts) {
  return async (files: string[]) => {
    return runCommand("where", globals, async (ctx) => {
      const rs = new ResultSet("where");
      const args = files.length === 0 ? [process.cwd()] : files;
      for (const f of args) {
        const abs = resolveFileArg(f, ctx);
        const depot = toDepotPath(abs, ctx);
        const rel = repoRelative(abs, ctx);
        const client = `//${ctx.wtName}/${rel}`;
        rs.addRecord(
          [
            { tag: "depotFile", value: depot },
            { tag: "clientFile", value: client },
            { tag: "path", value: abs },
          ],
          `${depot} ${client} ${abs}`,
        );
      }
      return rs;
    });
  };
}
