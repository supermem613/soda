import { ResultSet } from "../domain/ResultSet.js";
import { depotToRepoRel, runCommand } from "../runtime.js";
import { readPending } from "../sidecar/pending.js";
import { DEFAULT_CL } from "../domain/types.js";
import { formatOpenedPretty, type PrettyChangelist } from "../output/prettyOpened.js";
import type { SdGlobalOpts } from "../domain/types.js";

/**
 * sd opened [-c <cl>] [-a] [-p|--pretty] — list opened files.
 *
 * Default: list ALL opened files across every changelist (matches real SD
 * behavior — `sd opened` is client-wide). With -c <cl>, scope to that CL.
 * -a is a backward-compat no-op (was previously needed to widen the
 * default-only view; default is now already all CLs).
 *
 * -p / --pretty switches the text rendering to a grouped-by-CL block with
 * a 28-underscore header separator and per-action color on basenames,
 * inspired by Microsoft's `sdop.cmd`. Pretty is text-only — machine
 * formats (-Mj/--json/-ztag/-G) ignore the flag and emit their normal
 * structured output.
 *
 * Output line: //depot/path#rev - <action> change default (text)
 */
export function registerOpened(globals: SdGlobalOpts) {
  return async (cmdOpts: { c?: string; a?: boolean; pretty?: boolean }) => {
    return runCommand("opened", globals, async (ctx) => {
      const pending = readPending(ctx.repoId, ctx.wtName);
      const rs = new ResultSet("opened");

      const cls: string[] = cmdOpts.c
        ? [cmdOpts.c]
        : Object.keys(pending.changelists);

      const pretty = !!cmdOpts.pretty && globals.outputFormat === "text";

      let total = 0;
      const prettyChangelists: PrettyChangelist[] = [];

      for (const cl of cls) {
        const ch = pending.changelists[cl];
        if (!ch) {
          continue;
        }
        const prettyFiles: PrettyChangelist["files"] = [];
        for (const f of ch.files) {
          total += 1;
          if (pretty) {
            prettyFiles.push({
              workspacePath: f.workspacePath,
              depotPath: f.depotPath,
              action: f.action,
              type: f.type,
              haveRev: f.haveRev,
            });
            continue;
          }
          const revLabel = f.haveRev === "0" ? "1" : "head";
          const clLabel = cl === DEFAULT_CL ? "default change" : `change ${cl}`;
          rs.addRecord(
            [
              { tag: "path", value: depotToRepoRel(f.depotPath) },
              { tag: "rev", value: revLabel },
              { tag: "action", value: f.action },
              { tag: "cl", value: cl },
              { tag: "type", value: f.type },
            ],
            `${f.depotPath}#${revLabel} - ${f.action} ${clLabel} (${f.type})`,
          );
        }
        if (pretty) {
          prettyChangelists.push({ cl, description: ch.description, files: prettyFiles });
        }
      }

      if (total === 0) {
        if (globals.outputFormat === "text") {
          process.stderr.write("File(s) not opened on this client.\n");
        }
        return rs;
      }

      if (pretty) {
        const color = !!process.stdout.isTTY;
        const text = formatOpenedPretty(prettyChangelists, { color, repoRoot: ctx.repoRoot });
        if (text) {
          process.stdout.write(text);
        }
        return rs;
      }

      return rs;
    });
  };
}
