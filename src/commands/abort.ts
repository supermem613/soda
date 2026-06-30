import { runCommand } from "../runtime.js";
import { withCarryGuard } from "../workspace/carryJournal.js";
import { readMergeTransaction } from "../workspace/mergeTransaction.js";
import { abortMerge } from "./merge.js";
import { reactivateSidequestFinishAfterAbort, sidequestNameForTransaction } from "./sidequest.js";
import type { SdGlobalOpts } from "../domain/types.js";

export function registerAbort(globals: SdGlobalOpts) {
  return async () => {
    return runCommand("abort", globals, async (ctx) => {
      const txn = readMergeTransaction(ctx.workspaceDir, ctx.wtName);
      const result = await withCarryGuard(ctx.workspaceDir, ctx.wtName, () => abortMerge(ctx, "abort"));
      if (txn?.origin === "sidequest-finish") {
        await reactivateSidequestFinishAfterAbort(ctx, sidequestNameForTransaction(ctx, txn, "finishing"));
      }
      return result;
    });
  };
}
