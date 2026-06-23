import { ResultSet } from "../domain/ResultSet.js";
import { depotToRepoRel, runCommand } from "../runtime.js";
import { readPending } from "../workspace/pending.js";
import { readConflicts } from "../workspace/conflicts.js";
import { addConflictRecords, conflictOwners } from "./conflictView.js";
import { DEFAULT_CL } from "../domain/types.js";
import { ownedChunksLabel, unresolvedChunkWarnings } from "../chunks/display.js";
import type { SdGlobalOpts } from "../domain/types.js";

/**
 * sd opened [-c <cl>] [-a] — the pending-changelist view.
 *
 * Default: list every opened file across every changelist (matches real SD
 * behavior — `sd opened` is client-wide). With -c <cl>, scope to that CL.
 * -a is a backward-compat no-op (was previously needed to widen the
 * default-only view; default is now already all CLs).
 *
 * The structured output is a `kind`-discriminated stream so it absorbs the
 * old `sd pending` surface: each changelist that owns files emits a
 * `kind: "changelist"` record carrying its number, first-line description,
 * and file count, immediately followed by its `kind: "file"` records. An
 * agent reconstructs the per-CL grouping by reading the changelist record
 * then the files that follow under the same `cl`. This is the same flat
 * discriminator pattern `sd status` uses for its branch/file mix.
 */
export function registerOpened(globals: SdGlobalOpts) {
  return async (cmdOpts: { c?: string; a?: boolean }) => {
    return runCommand("opened", globals, async (ctx) => {
      const pending = readPending(ctx.workspaceDir, ctx.wtName);
      const rs = new ResultSet("opened");

      const cls: string[] = cmdOpts.c
        ? [cmdOpts.c]
        : Object.keys(pending.changelists);

      for (const cl of cls) {
        const ch = pending.changelists[cl];
        if (!ch) {
          continue;
        }

        // A named/numbered CL is an explicit agent-created bucket: surface its
        // header even when empty so created/submitted/cleared CLs stay visible
        // (this is what absorbs the old `sd pending`). The default CL is the
        // implicit auto-discovery sink, so an empty default is the "nothing
        // opened" state and prints no header.
        const showHeader = cl !== DEFAULT_CL || ch.files.length > 0;
        if (showHeader) {
          const desc = (ch.description ?? "").split(/\r?\n/)[0] || "";
          const header =
            cl === DEFAULT_CL
              ? `Change default (${ch.files.length} file(s))`
              : `Change ${cl}${desc ? ` '${desc}'` : ""} (${ch.files.length} file(s))`;
          rs.addRecord(
            [
              { tag: "kind", value: "changelist" },
              { tag: "cl", value: cl },
              { tag: "description", value: desc },
              { tag: "fileCount", value: ch.files.length },
            ],
            header,
          );
        }

        for (const f of ch.files) {
          const revLabel = f.haveRev === "0" ? "1" : "head";
          const clLabel = cl === DEFAULT_CL ? "default change" : `change ${cl}`;
          const chunks = ownedChunksLabel(pending.chunkOwnership, ctx.repoRoot, f.depotPath, f.workspacePath, f.action, f.type, cl);
          const tags = [
            { tag: "kind", value: "file" },
            { tag: "path", value: depotToRepoRel(f.depotPath) },
            { tag: "rev", value: revLabel },
            { tag: "action", value: f.action },
            { tag: "cl", value: cl },
            { tag: "type", value: f.type },
          ];
          if (chunks) {
            tags.push({ tag: "chunks", value: chunks });
          }
          rs.addRecord(
            tags,
            `${f.depotPath}#${revLabel} - ${f.action} ${clLabel} (${f.type})${chunks ? ` [chunks ${chunks}]` : ""}`,
          );
        }
      }

      for (const w of unresolvedChunkWarnings(pending.chunkOwnership, ctx.repoRoot)) {
        process.stderr.write(`${w}\n`);
      }

      const carried = readConflicts(ctx.workspaceDir, ctx.wtName).conflicts;
      const scoped = cmdOpts.c
        ? carried.filter((c) => conflictOwners(pending, c).includes(cmdOpts.c!))
        : carried;
      addConflictRecords(rs, scoped, pending);

      return rs;
    });
  };
}

