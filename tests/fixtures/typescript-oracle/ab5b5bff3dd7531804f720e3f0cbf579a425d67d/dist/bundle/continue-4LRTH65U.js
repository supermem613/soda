import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  completeSidequestFinishAfterContinue,
  sidequestNameForTransaction
} from "./chunk-HSZNSIYA.js";
import "./chunk-IELYTNOY.js";
import "./chunk-KXGLHKM5.js";
import "./chunk-FUS2ZEMR.js";
import "./chunk-QBFXJRAR.js";
import "./chunk-XRVT4HUR.js";
import "./chunk-OJDWYB2N.js";
import "./chunk-XDN6JO7E.js";
import "./chunk-ANZCHQB5.js";
import {
  finalizeMerge
} from "./chunk-AYY57MDC.js";
import "./chunk-CIQZB5VU.js";
import {
  readMergeTransaction
} from "./chunk-XKYPAPXZ.js";
import "./chunk-M3UCV6DB.js";
import "./chunk-B5K2X74M.js";
import {
  ResultSet
} from "./chunk-LALMPOE7.js";
import {
  runCommand
} from "./chunk-IPXSZ7BA.js";
import {
  mutateStreams,
  publishActiveSidequestFor,
  pushFailedMessage,
  pushFf
} from "./chunk-EV4QPXXP.js";
import "./chunk-25AFDZPO.js";
import "./chunk-3MS64B5W.js";
import "./chunk-5OFI3CXK.js";
import {
  SodaError
} from "./chunk-4KH43DDD.js";
import "./chunk-AMUQ37X2.js";
import "./chunk-3HOS3ZNI.js";
import "./chunk-RV4J47W2.js";
import "./chunk-2XO6535U.js";
import "./chunk-T22NTAT5.js";
import "./chunk-HXGHUAAV.js";

// src/commands/continue.ts
function registerContinue(globals) {
  return async () => {
    return runCommand("continue", globals, async (ctx) => {
      const txn = readMergeTransaction(ctx.workspaceDir, ctx.wtName);
      if (!txn) {
        throw new SodaError({
          sdMessage: "soda: no conflict transaction in progress to continue.",
          hint: "Run a merge, pull, sync, or sidequest refresh that stops at conflicts first."
        });
      }
      let commit = null;
      if (txn.origin === "sidequest-refresh" || txn.origin === "sidequest-finish") {
        const finalized2 = await finalizeMerge(ctx, {});
        commit = /* SAFETY: asserted as string | null. */
        finalized2.records[0]?.fields.find((f) => f.tag === "commit")?.value ?? null;
      }
      if (txn.origin === "sidequest-refresh") {
        const rs2 = new ResultSet("continue");
        rs2.addRecord(
          [
            { tag: "status", value: "refreshed" },
            { tag: "commit", value: commit },
            { tag: "target", value: txn.targetRef }
          ],
          "Continued the sidequest refresh."
        );
        return rs2;
      }
      if (txn.origin === "sidequest-finish") {
        const sidequestName = sidequestNameForTransaction(
          ctx,
          /* SAFETY: asserted as MergeTransaction. */
          txn,
          "finishing"
        );
        const completed = await completeSidequestFinishAfterContinue(ctx, sidequestName, txn.incomingCommit, String(commit ?? ""));
        const rs2 = new ResultSet("continue");
        rs2.addRecord(
          [
            { tag: "status", value: "finished" },
            { tag: "name", value: completed.name },
            { tag: "commit", value: commit },
            { tag: "pruned", value: completed.pruned }
          ],
          "Continued the sidequest finish."
        );
        return rs2;
      }
      const finalized = await finalizeMerge(ctx, {});
      commit = /* SAFETY: asserted as string | null. */
      finalized.records[0]?.fields.find((f) => f.tag === "commit")?.value ?? null;
      if (txn.origin === "sync-step") {
        if (!txn.remote || !commit) {
          throw new SodaError({
            sdMessage: "soda: cannot continue sync; the conflict transaction is missing its remote finalizer."
          });
        }
        const pushed = pushFf(txn.remote.name, String(commit), txn.remote.branch, ctx.repoRoot);
        if (pushed.kind !== "ok") {
          throw new SodaError({
            sdMessage: pushFailedMessage("sync", txn.remote.name, txn.remote.branch, pushed.stderr),
            hint: "The local merge is finalized. Re-run 'sd sync' after reconciling the moved remote."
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
            binding.remote = txn.remote.name;
            binding.remoteBranch = txn.remote.branch;
            binding.lastPushedTip = commit;
            if (binding.pr) {
              binding.pr.lastSeenRemoteTip = commit;
              binding.pr.updatedAt = (/* @__PURE__ */ new Date()).toISOString();
            }
          });
        }
        const rs2 = new ResultSet("continue");
        rs2.addRecord(
          [
            { tag: "status", value: "synced" },
            { tag: "commit", value: commit },
            { tag: "target", value: txn.targetRef },
            { tag: "remote", value: txn.remote.name },
            { tag: "branch", value: txn.remote.branch },
            { tag: "pushed", value: true }
          ],
          "Continued the sync conflict transaction and published the resolved merge."
        );
        return rs2;
      }
      const rs = new ResultSet("continue");
      rs.addRecord(
        [
          { tag: "status", value: "merged" },
          { tag: "commit", value: commit },
          { tag: "target", value: txn.targetRef }
        ],
        "Continued the active conflict transaction."
      );
      return rs;
    });
  };
}
export {
  registerContinue
};
