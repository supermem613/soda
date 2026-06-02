import { ResultSet } from "../domain/ResultSet.js";
import { runCommand } from "../runtime.js";
import { readPending } from "../sidecar/pending.js";
import type { SdGlobalOpts } from "../domain/types.js";

/**
 * sd pending — list pending changelists in this workspace.
 */
export function registerPending(globals: SdGlobalOpts) {
  return async () => {
    return runCommand("pending", globals, async (ctx) => {
      const pending = readPending(ctx.repoId, ctx.wtName);
      const rs = new ResultSet("pending");
      for (const [cl, ch] of Object.entries(pending.changelists)) {
        const desc = ch.description?.split(/\r?\n/)[0] || "(no description)";
        rs.addRecord(
          [
            { tag: "change", value: cl },
            { tag: "description", value: desc },
            { tag: "fileCount", value: ch.files.length },
          ],
          `Change ${cl} *pending* '${desc}' (${ch.files.length} file(s))`,
        );
      }
      return rs;
    });
  };
}
