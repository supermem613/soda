import { StructuredResult } from "../domain/StructuredResult.js";
import type { SdGlobalOpts } from "../domain/types.js";
import { SodaError } from "../errors.js";
import { refreshStaleCheckout } from "../reconcile/staleCheckout.js";
import { runCommand, runDiagnosticCommand, runMutatingCommand } from "../runtime.js";
import { adoptOwnershipOperation } from "../chunks/adopt.js";
import { exportState, importState } from "./stateArchive.js";
import { scanRecoveryArtifacts } from "./recoveryScan.js";

interface RecoveryOptions {
  output?: string;
  from?: string;
  operationId?: string;
}

export function registerRecovery(globals: SdGlobalOpts) {
  return async (op: string | undefined, opts: RecoveryOptions) => {
    switch (op ?? "scan") {
      case "export":
        return runCommand("recovery", globals, (ctx) => exportState(ctx, opts.output, "recovery"));
      case "import":
        return runMutatingCommand("recovery", globals, "importing soda recovery state", (ctx) => importState(ctx, opts.from, "recovery"));
      case "scan":
        return runDiagnosticCommand("recovery", globals, async (ctx) =>
          new StructuredResult("recovery", scanRecoveryArtifacts({
            repoRoot: ctx.repoRoot,
            workspaceDir: ctx.workspaceDir,
            wtName: ctx.wtName,
            homeDir: ctx.homeDir,
            staleCheckoutRefresh: ctx.staleCheckoutRefresh,
          })), { unsubmitRecoveryAccess: "all-worktrees" });
      case "adopt":
        if (!opts.operationId || opts.operationId.trim().length === 0) {
          throw new SodaError({ sdMessage: "soda: recovery adopt requires an operation ID.", hint: "Use `sd recovery adopt <operationId>` from `sd recovery scan`." });
        }
        if (opts.output !== undefined || opts.from !== undefined) {
          throw new SodaError({ sdMessage: "soda: recovery adopt does not accept export or import file options." });
        }
        return runDiagnosticCommand("recovery", globals, async (ctx) => {
          const result = await adoptOwnershipOperation({
            repoRoot: ctx.repoRoot,
            workspaceDir: ctx.workspaceDir,
            wtName: ctx.wtName,
          }, opts.operationId!);
          return new StructuredResult("recovery", result);
        }, { unsubmitRecoveryAccess: "all-worktrees" }, "exclusive-command");
      case "fix":
        return runMutatingCommand("recovery", globals, "repairing a stale sidequest checkout marker", async (ctx) => {
          const result = ctx.staleCheckoutRefresh.refreshed
            ? ctx.staleCheckoutRefresh
            : await refreshStaleCheckout(ctx.workspaceDir, ctx.wtName, ctx.repoRoot);
          type DataValueContract = {
            op: "fix";
            worktree: string;
            refreshed: boolean;
            action: string;
            from?: string;
            to?: string;
          };
const data: DataValueContract = {
            op: "fix",
            worktree: ctx.wtName,
            refreshed: result.refreshed,
            action: result.refreshed ? "repaired stale checkout marker" : "no stale checkout marker",
          };
          if (result.refreshed) {
            data.from = result.from;
            data.to = result.to;
          }
          return new StructuredResult("recovery", data);
        });
      default:
        throw new SodaError({ sdMessage: `soda: unknown recovery operation "${op}".`, hint: "Use one of: export, import, scan, fix." });
    }
  };
}
