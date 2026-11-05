import { StructuredResult } from "../domain/StructuredResult.js";
import { DEFAULT_CL, isValidPendingClName, type SdGlobalOpts } from "../domain/types.js";
import { invalidPendingClName, SodaError } from "../errors.js";
import { depotToRepoRel, resolveFileArg, runOwnershipCommand, toDepotPath } from "../runtime.js";
import { withLock } from "../workspace/locks.js";
import { resolveCheckpointOwnership, selectOwnershipRegions, type OwnershipSelector } from "../chunks/ownership.js";
import { assignTextOwnership, readTextOwnershipSnapshot } from "../chunks/store.js";
import { assertConcreteRepoFileArg } from "./pathPolicy.js";

export function registerChunk(globals: SdGlobalOpts) {
  return async (spec: string | undefined, opts: { c?: string; d?: boolean }) => {
    return runOwnershipCommand("chunk", globals, async (ctx) => {
      const cl = opts.d ? DEFAULT_CL : opts.c;
      if (!cl || !isValidPendingClName(cl)) {
        throw cl ? invalidPendingClName(cl) : new SodaError({ sdMessage: "Usage: chunk -c <cl> <file>:<start>-<end> | chunk -d <file>:<start>-<end>" });
      }
      if (!opts.d && cl === DEFAULT_CL) {
        throw new SodaError({ sdMessage: "Use chunk -d to return selected regions to default." });
      }
      const match = /^(.*):(?:@([0-9a-f]{64})|(\d+)-(\d+))$/.exec(spec ?? "");
      if (!match) {
        throw new SodaError({ sdMessage: "Expected <file>:<start>-<end> or <file>:@<full-region-reference>." });
      }
      assertConcreteRepoFileArg("chunk", match[1]);
      const selector: OwnershipSelector = match[2] !== undefined ? { kind: "region", ref: match[2] }
        : { kind: "range", start: Number(match[3]), end: Number(match[4]) };
      const depot = toDepotPath(resolveFileArg(match[1], ctx), ctx);
      return withLock(ctx.workspaceDir, async () => {
        const current = resolveCheckpointOwnership(readTextOwnershipSnapshot(ctx, depot).input);
        const count = selectOwnershipRegions(current, selector).length;
        const assigned = await assignTextOwnership(ctx, depot, { cl, selector, sourceToken: current.sourceToken });
        return new StructuredResult("chunk", [{
          path: depotToRepoRel(depot), cl, chunkCount: count, replacedClaims: assigned.replacedClaims,
        }]);
      });
    });
  };
}
