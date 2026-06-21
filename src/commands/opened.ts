import fs from "node:fs";
import path from "node:path";
import { ResultSet } from "../domain/ResultSet.js";
import { depotToRepoRel, runCommand } from "../runtime.js";
import { readPending } from "../sidecar/pending.js";
import { DEFAULT_CL } from "../domain/types.js";
import { formatOpenedPretty, type PrettyChangelist } from "../output/prettyOpened.js";
import { readHeadBlob } from "../chunks/reconstruct.js";
import { formatOwnedRanges, ownedChunkRanges } from "../chunks/ownership.js";
import type { SdGlobalOpts } from "../domain/types.js";

/**
 * sd opened [-c <cl>] [-a] [-p|--pretty] — the pending-changelist view.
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
 *
 * -p / --pretty switches the text rendering to a grouped-by-CL block with
 * a 28-underscore header separator and per-action color on basenames,
 * inspired by Microsoft's `sdop.cmd`. Pretty is text-only — machine
 * formats (-Mj/--json/-ztag/-G) ignore the flag and emit their normal
 * structured output.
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

      let emitted = 0;
      const prettyChangelists: PrettyChangelist[] = [];

      for (const cl of cls) {
        const ch = pending.changelists[cl];
        if (!ch) {
          continue;
        }

        if (pretty) {
          const prettyFiles: PrettyChangelist["files"] = ch.files.map((f) => ({
            workspacePath: f.workspacePath,
            depotPath: f.depotPath,
            action: f.action,
            type: f.type,
            haveRev: f.haveRev,
          }));
          prettyChangelists.push({ cl, description: ch.description, files: prettyFiles });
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
          emitted += 1;
        }

        for (const f of ch.files) {
          emitted += 1;
          const revLabel = f.haveRev === "0" ? "1" : "head";
          const clLabel = cl === DEFAULT_CL ? "default change" : `change ${cl}`;
          const chunks = ownedChunksFor(pending, ctx.repoRoot, f.depotPath, f.workspacePath, f.action, f.type, cl);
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

      if (pretty) {
        // The visibility rule is shared with the non-pretty path: an empty
        // non-default CL still renders a header, so formatOpenedPretty drives
        // the empty-state notice. An empty result means only an empty default
        // remained.
        const color = !!process.stdout.isTTY;
        const text = formatOpenedPretty(prettyChangelists, { color, repoRoot: ctx.repoRoot });
        if (text) {
          process.stdout.write(text);
        } else if (globals.outputFormat === "text") {
          process.stderr.write("File(s) not opened on this client.\n");
        }
        return rs;
      }

      if (emitted === 0) {
        if (globals.outputFormat === "text") {
          process.stderr.write("File(s) not opened on this client.\n");
        }
      }

      return rs;
    });
  };
}

/**
 * For a chunk-split text file, the compact worktree line ranges this changelist
 * owns (e.g. "2" or "2-4,7"). Returns null when the file has no chunk ownership
 * so a whole-file entry renders unchanged. Best-effort: a missing HEAD blob or
 * unreadable worktree file simply omits the annotation.
 */
function ownedChunksFor(
  pending: ReturnType<typeof readPending>,
  repoRoot: string,
  depotPath: string,
  workspacePath: string,
  action: string,
  type: string,
  cl: string,
): string | null {
  if (action !== "edit" || type !== "text") {
    return null;
  }
  const assignments = pending.chunkOwnership?.[depotPath];
  if (!assignments || assignments.length === 0) {
    return null;
  }
  const rel = path.relative(repoRoot, workspacePath).split(path.sep).join("/");
  const headBytes = readHeadBlob(repoRoot, rel);
  if (headBytes === null || !fs.existsSync(workspacePath)) {
    return null;
  }
  const workBytes = fs.readFileSync(workspacePath);
  const ranges = ownedChunkRanges(headBytes, workBytes, assignments, cl, DEFAULT_CL);
  return ranges.length > 0 ? formatOwnedRanges(ranges) : null;
}
