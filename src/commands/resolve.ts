import fs from "node:fs";
import { ResultSet } from "../domain/ResultSet.js";
import { resolveFileArg, repoRelative, runCommand } from "../runtime.js";
import { readConflicts, writeConflictsDirect } from "../workspace/conflicts.js";
import { healCarriedConflicts } from "./conflictHeal.js";
import { assertNoCarryJournal } from "../workspace/carryJournal.js";
import { withLock } from "../workspace/locks.js";
import { hasConflictMarkers } from "../git/conflictMarkers.js";
import { SodaError } from "../errors.js";
import type { SdGlobalOpts } from "../domain/types.js";

/**
 * sd resolve <file> — clear a carried conflict once the file has been
 * reconciled. The current worktree content becomes the resolution and the file
 * stays a normal opened edit. soda refuses to resolve a file that still holds
 * conflict markers, so a half-resolved file is never silently marked done.
 */
export function registerResolve(globals: SdGlobalOpts) {
  return async (file: string) => {
    return runCommand("resolve", globals, async (ctx) => {
      const repoRel = repoRelative(resolveFileArg(file, ctx), ctx);
      const abs = resolveFileArg(file, ctx);

      // Read the record, marker-check, and clear under ONE WORKSPACE lock so the
      // decision and the write are atomic against a concurrent pull that may be
      // recording a fresh conflict for this path. writeConflictsDirect skips
      // locking because we already hold WORKSPACE; mutateConflicts would re-lock it.
      await withLock(ctx.workspaceDir, async () => {
        // An interrupted pull may have left a durable carry journal: the conflict
        // is not yet recorded, so refuse rather than clear nothing / accept base.
        assertNoCarryJournal(ctx.workspaceDir, ctx.wtName, "resolving");
        // An interrupted reconcile may have left this conflict with no worktree
        // markers (the file sits at the rebased base). Re-materialize from the
        // record first so resolve refuses on the restored markers instead of
        // silently clearing the conflict and accepting the base bytes.
        healCarriedConflicts(ctx);
        const { conflicts } = readConflicts(ctx.workspaceDir, ctx.wtName);
        if (!conflicts.some((c) => c.path === repoRel)) {
          throw new SodaError({
            sdMessage: `soda: no carried conflict at ${repoRel}.`,
            hint: "Run 'sd conflicts' to list carried conflicts.",
          });
        }

        const content = fs.existsSync(abs) ? fs.readFileSync(abs) : Buffer.alloc(0);
        if (hasConflictMarkers(content)) {
          throw new SodaError({
            sdMessage: `soda: ${repoRel} still contains conflict markers.`,
            hint: "Edit the file to remove the <<<<<<< / ======= / >>>>>>> markers, then run 'sd resolve' again.",
          });
        }

        writeConflictsDirect(ctx.workspaceDir, ctx.wtName, {
          version: 1,
          conflicts: conflicts.filter((c) => c.path !== repoRel),
        });
      });

      const rs = new ResultSet("resolve");
      rs.addRecord(
        [
          { tag: "status", value: "resolved" },
          { tag: "path", value: repoRel },
        ],
        `Resolved ${repoRel}.`,
      );
      return rs;
    });
  };
}
