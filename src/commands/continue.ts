import { ResultSet } from "../domain/ResultSet.js";
import { runCommand } from "../runtime.js";
import { SodaError } from "../errors.js";
import { readMergeTransaction } from "../workspace/mergeTransaction.js";
import { finalizeMerge } from "./submit.js";
import { completeSidequestFinishAfterContinue, sidequestNameForTransaction } from "./sidequest.js";
import { pushFf, pushFailedMessage } from "../git/divergence.js";
import { mutateStreams } from "../workspace/streams.js";
import type { SdGlobalOpts, MergeTransaction } from "../domain/types.js";
import { publishActiveSidequestFor } from "../sidequest/active.js";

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
      let commit: string | null = null;
      if (txn.origin === "sidequest-refresh" || txn.origin === "sidequest-finish") {
        const finalized = await finalizeMerge(ctx, undefined);
        commit = /* SAFETY: asserted as string | null. */ (finalized.records[0]?.fields.find((f) => f.tag === "commit")?.value ?? null) as string | null;
      }
      if (txn.origin === "sidequest-refresh") {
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
        const sidequestName = sidequestNameForTransaction(ctx, /* SAFETY: asserted as MergeTransaction. */ txn as MergeTransaction, "finishing");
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
      const finalized = await finalizeMerge(ctx, undefined);
      commit = /* SAFETY: asserted as string | null. */ (finalized.records[0]?.fields.find((f) => f.tag === "commit")?.value ?? null) as string | null;
      if (txn.origin === "sync-step") {
        if (!txn.remote || !commit) {
          throw new SodaError({
            sdMessage: "soda: cannot continue sync; the conflict transaction is missing its remote finalizer.",
          });
        }
        const pushed = pushFf(txn.remote.name, String(commit), txn.remote.branch, ctx.repoRoot);
        if (pushed.kind !== "ok") {
          throw new SodaError({
            sdMessage: pushFailedMessage("sync", txn.remote.name, txn.remote.branch, pushed.stderr),
            hint: "The local merge is finalized. Re-run 'sd sync' after reconciling the moved remote.",
          });
        }
        const targetStream = txn.targetRef.match(/^refs\/sd\/streams\/(.+)$/)?.[1];
        if (targetStream) {
          await publishActiveSidequestFor(ctx.repoRoot, ctx.wtName, ctx.homeDir);
          await mutateStreams(ctx.workspaceDir, (streams) => {
            const binding = streams.streams[targetStream];
            if (!binding) {
              return;
            }
            binding.remote = txn.remote!.name;
            binding.remoteBranch = txn.remote!.branch;
            binding.lastPushedTip = commit!;
            if (binding.pr) {
              binding.pr.lastSeenRemoteTip = commit!;
              binding.pr.updatedAt = new Date().toISOString();
            }
          });
        }
        const rs = new ResultSet("continue");
        rs.addRecord(
          [
            { tag: "status", value: "synced" },
            { tag: "commit", value: commit },
            { tag: "target", value: txn.targetRef },
            { tag: "remote", value: txn.remote.name },
            { tag: "branch", value: txn.remote.branch },
            { tag: "pushed", value: true },
          ],
          "Continued the sync conflict transaction and published the resolved merge.",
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
    }, { ownershipRecoveryAccess: "inspect" });
  };
}
