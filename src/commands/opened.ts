import { ResultSet } from "../domain/ResultSet.js";
import { runCommand } from "../runtime.js";
import { readPending } from "../sidecar/pending.js";
import { DEFAULT_CL } from "../domain/types.js";
import type { SdGlobalOpts } from "../domain/types.js";

/**
 * sd opened [-c <cl>] [-a] — list opened files.
 *
 * Default: list opened files in DEFAULT_CL. With -a, list all CLs.
 * With -c <cl>, list only that CL.
 *
 * Output line: //depot/path#rev - <action> change default (text)
 */
export function registerOpened(globals: SdGlobalOpts) {
  return async (cmdOpts: { c?: string; a?: boolean }) => {
    return runCommand("opened", globals, async (ctx) => {
      const pending = readPending(ctx.repoId, ctx.wtName);
      const rs = new ResultSet("opened");

      const cls: string[] = cmdOpts.a
        ? Object.keys(pending.changelists)
        : cmdOpts.c
          ? [cmdOpts.c]
          : [DEFAULT_CL];

      let total = 0;
      for (const cl of cls) {
        const ch = pending.changelists[cl];
        if (!ch) {
          continue;
        }
        for (const f of ch.files) {
          total += 1;
          const revLabel = f.haveRev === "0" ? "1" : "head";
          const clLabel = cl === DEFAULT_CL ? "default change" : `change ${cl}`;
          rs.addRecord(
            [
              { tag: "depotFile", value: f.depotPath },
              { tag: "rev", value: revLabel },
              { tag: "action", value: f.action },
              { tag: "change", value: cl },
              { tag: "type", value: f.type },
            ],
            `${f.depotPath}#${revLabel} - ${f.action} ${clLabel} (${f.type})`,
          );
        }
      }

      if (total === 0) {
        if (globals.outputFormat === "text") {
          process.stderr.write("File(s) not opened on this client.\n");
        }
      }
      return rs;
    });
  };
}
