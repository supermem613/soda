import { ResultSet } from "../domain/ResultSet.js";
import { resolveFileArg, repoRelative, runCommand } from "../runtime.js";
import { assertNoCarryJournal } from "../workspace/carryJournal.js";
import { withLock } from "../workspace/locks.js";
import { applyResolution } from "../merge/applyResolution.js";
import { SodaError } from "../errors.js";
import type { SdGlobalOpts } from "../domain/types.js";

/**
 * sd resolve <file> — clear a carried conflict once the file has been
 * reconciled. The current worktree content becomes the resolution and the file
 * stays a normal opened edit. soda refuses to resolve a file that still holds
 * conflict markers, so a half-resolved file is never silently marked done.
 */
export function registerResolve(globals: SdGlobalOpts) {
  return async (file: string, cmdOpts: { accept?: string; chunk?: string } = {}) => {
    return runCommand("resolve", globals, async (ctx) => {
      const repoRel = repoRelative(resolveFileArg(file, ctx), ctx);

      if (cmdOpts.chunk !== undefined && cmdOpts.accept === undefined) {
        throw new SodaError({
          sdMessage: "soda: --chunk requires --accept <ref>.",
          hint: "Run 'sd conflicts --chunks' for chunk ids and side refs, then 'sd resolve <file> --chunk <id> --accept <ref>'.",
        });
      }

      // Read the record, marker-check, and clear under ONE WORKSPACE lock so the
      // decision and the write are atomic against a concurrent pull that may be
      // recording a fresh conflict for this path. applyResolution skips locking
      // because we already hold WORKSPACE; mutateConflicts would re-lock it.
      await withLock(ctx.workspaceDir, async () => {
        // An interrupted pull may have left a durable carry journal: the conflict
        // is not yet recorded, so refuse rather than clear nothing / accept base.
        assertNoCarryJournal(ctx.workspaceDir, ctx.wtName, "resolving");
        if (cmdOpts.chunk !== undefined) {
          applyResolution(ctx, { kind: "take-chunk-ref", path: repoRel, chunkId: cmdOpts.chunk, ref: cmdOpts.accept! });
        } else if (cmdOpts.accept !== undefined) {
          applyResolution(ctx, { kind: "take-ref", path: repoRel, ref: cmdOpts.accept });
        } else {
          applyResolution(ctx, { kind: "take-worktree", path: repoRel });
        }
      });

      const rs = new ResultSet("resolve");
      rs.addRecord(
        [
          { tag: "status", value: "resolved" },
          { tag: "path", value: repoRel },
          ...(cmdOpts.chunk !== undefined ? [{ tag: "chunk", value: cmdOpts.chunk }] : []),
          ...(cmdOpts.accept !== undefined ? [{ tag: "accepted", value: cmdOpts.accept }] : []),
        ],
        `Resolved ${repoRel}.`,
      );
      return rs;
    });
  };
}
