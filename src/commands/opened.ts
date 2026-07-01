import { StructuredResult } from "../domain/StructuredResult.js";
import { depotToRepoRel, runCommand } from "../runtime.js";
import { fileVisibleForChangelist, readPending } from "../workspace/pending.js";
import { readConflicts } from "../workspace/conflicts.js";
import { conflictOwners } from "./conflictView.js";
import { DEFAULT_CL } from "../domain/types.js";
import { ownedChunksLabel, unresolvedChunkWarnings } from "../chunks/display.js";
import type { SdGlobalOpts } from "../domain/types.js";

interface OpenedFile {
  path: string;
  rev: string;
  action: string;
  type: string;
  chunks?: string;
}

interface OpenedChangelist {
  cl: string;
  description: string;
  files: OpenedFile[];
}

interface OpenedConflict {
  path: string;
  cls: string[];
}

/**
 * sd opened [-c <cl>] [-a] — the pending-changelist view.
 *
 * Default: list every opened file across every changelist (matches real SD
 * behavior — `sd opened` is client-wide). With -c <cl>, scope to that CL.
 * -a is a backward-compat no-op (was previously needed to widen the
 * default-only view; default is now already all CLs).
 *
 * The structured output nests files under their owning changelist:
 * `data.changelists[].files[]`. A named/numbered changelist appears even when
 * it owns no files (an empty `files` array) so created/cleared/submitted CLs
 * stay visible — this is what absorbs the old `sd pending` surface. Carried
 * conflicts are a sibling concern and live in a top-level `data.conflicts[]`
 * (a conflict can be owned by more than one changelist, so it is not nested
 * under a single CL).
 */
export function registerOpened(globals: SdGlobalOpts) {
  return async (cmdOpts: { c?: string; a?: boolean }) => {
    return runCommand("opened", globals, async (ctx) => {
      const pending = readPending(ctx.workspaceDir, ctx.wtName);

      const cls: string[] = cmdOpts.c
        ? [cmdOpts.c]
        : Object.keys(pending.changelists);

      const changelists: OpenedChangelist[] = [];

      for (const cl of cls) {
        const ch = pending.changelists[cl];
        if (!ch) {
          continue;
        }

        // The default changelist is the implicit auto-discovery sink, so an
        // empty default is the "nothing opened" state and is omitted. A
        // named/numbered changelist is an explicit agent-created bucket, so it
        // stays visible even when empty.
        const showHeader = cl !== DEFAULT_CL || ch.files.length > 0;
        if (!showHeader) {
          continue;
        }

        const description = (ch.description ?? "").split(/\r?\n/)[0] || "";
        const files: OpenedFile[] = ch.files.flatMap((f) => {
          if (!fileVisibleForChangelist(pending, ctx.repoRoot, cl, f)) {
            return [];
          }
          const rev = f.haveRev === "0" ? "1" : "head";
          const chunks = ownedChunksLabel(pending.chunkOwnership, ctx.repoRoot, f.depotPath, f.workspacePath, f.action, f.type, cl);
          const file: OpenedFile = {
            path: depotToRepoRel(f.depotPath),
            rev,
            action: f.action,
            type: f.type,
          };
          if (chunks) {
            file.chunks = chunks;
          }
          return [file];
        });

        changelists.push({ cl, description, files });
      }

      for (const w of unresolvedChunkWarnings(pending.chunkOwnership, ctx.repoRoot)) {
        process.stderr.write(`${w}\n`);
      }

      const carried = readConflicts(ctx.workspaceDir, ctx.wtName).conflicts;
      const scoped = cmdOpts.c
        ? carried.filter((c) => conflictOwners(pending, c).includes(cmdOpts.c!))
        : carried;
      const conflicts: OpenedConflict[] = scoped.map((c) => ({
        path: c.path,
        cls: conflictOwners(pending, c),
      }));

      return new StructuredResult("opened", { changelists, conflicts });
    });
  };
}


