import { ResultSet } from "../domain/ResultSet.js";
import { runCommand } from "../runtime.js";
import { SodaError } from "../errors.js";
import { readMergeTransaction } from "../workspace/mergeTransaction.js";
import { finalizeMerge } from "./submit.js";
import { completeSidequestFinishAfterContinue, completeSidequestRefreshAfterContinue, sidequestNameForTransaction } from "./sidequest.js";
import type { SdGlobalOpts, MergeTransaction } from "../domain/types.js";

export function registerContinue(globals: SdGlobalOpts) {
  return async () => {
    return runCommand("continue", globals, async (ctx) => {
      const txn = readMergeTransaction(ctx.workspaceDir, ctx.wtName);
      if (!txn) {
        throw new SodaError({
          sdMessage: "soda: no conflict transaction in progress to continue.",
          hint: "Run a merge, pull, sync, or sidequest refresh that stops at conflicts first.",
        });
      }
      const finalized = await finalizeMerge(ctx, {});
      const commit = finalized.records[0]?.fields.find((f) => f.tag === "commit")?.value ?? null;
      if (txn.origin === "sidequest-refresh") {
        const sidequestName = sidequestNameForTransaction(ctx, txn, "active");
        await completeSidequestRefreshAfterContinue(ctx, sidequestName, txn.incomingCommit);
        const rs = new ResultSet("continue");
        rs.addRecord(
          [
            { tag: "status", value: "refreshed" },
            { tag: "commit", value: commit },
            { tag: "target", value: txn.targetRef },
          ],
          "Continued the sidequest refresh.",
        );
        return rs;
      }
      if (txn.origin === "sidequest-finish") {
        const sidequestName = sidequestNameForTransaction(ctx, txn as MergeTransaction, "finishing");
        const completed = await completeSidequestFinishAfterContinue(ctx, sidequestName, txn.incomingCommit, String(commit ?? ""));
        const rs = new ResultSet("continue");
        rs.addRecord(
          [
            { tag: "status", value: "finished" },
            { tag: "name", value: completed.name },
            { tag: "commit", value: commit },
            { tag: "pruned", value: completed.pruned },
          ],
          "Continued the sidequest finish.",
        );
        return rs;
      }
      const rs = new ResultSet("continue");
      rs.addRecord(
        [
          { tag: "status", value: "merged" },
          { tag: "commit", value: commit },
          { tag: "target", value: txn.targetRef },
        ],
        "Continued the active conflict transaction.",
      );
      return rs;
    });
  };
}
