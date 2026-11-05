import { SodaError } from "../errors.js";
import { createOwnershipCheckpoint, type OwnershipClaim, type TextOwnershipCheckpoint } from "./checkpoint.js";
import { writeOwnershipEvidence } from "./evidence.js";
import { prepareOwnershipAssignment, type OwnershipAssignmentRequest } from "./mutate.js";
import { resolveCheckpointOwnership, type OwnershipInput, type OwnershipResolution } from "./ownership.js";

export interface PreparedOwnershipPublication {
  status: "prepared";
  sourceToken: string;
  path: string;
  depotPath: string;
  replacedClaims: OwnershipClaim[];
  checkpoint: TextOwnershipCheckpoint;
}

export function validateOwnershipPublicationSource(
  prepared: PreparedOwnershipPublication,
  current: OwnershipResolution,
): void {
  if (prepared.sourceToken !== current.sourceToken) {
    throw new SodaError({
      code: "OWNERSHIP_CHANGED",
      sdMessage: `soda: ownership changed for ${prepared.path} after publication preparation.`,
      hint: "Read the current file ownership and select the region again before retrying.",
      detail: { code: "OWNERSHIP_CHANGED", path: prepared.path, sourceToken: current.sourceToken,
        expectedSourceToken: prepared.sourceToken },
    });
  }
}

export async function prepareOwnershipPublication(
  ctx: Parameters<typeof writeOwnershipEvidence>[0],
  input: OwnershipInput,
  request: OwnershipAssignmentRequest,
): Promise<PreparedOwnershipPublication> {
  const resolution = resolveCheckpointOwnership(input);
  const draft = prepareOwnershipAssignment(resolution, request);
  const source = {
    sourceToken: draft.sourceToken, path: draft.path, depotPath: draft.depotPath, replacedClaims: draft.replacedClaims,
  };
  if (draft.status === "resolved") {
    return { ...source, status: "prepared", checkpoint: draft.checkpoint };
  }
  const archive = await writeOwnershipEvidence(ctx, { [draft.depotPath]: draft.previous });
  const checkpoint = createOwnershipCheckpoint({
    kind: "text", baseIdentity: draft.baseIdentity, base: draft.base, work: draft.work, regions: draft.regions, archive,
  });
  if (checkpoint.kind !== "text") {
    throw new SodaError({ code: "OWNERSHIP_INVARIANT", sdMessage: "Ownership publication did not produce a text checkpoint." });
  }
  return { ...source, status: "prepared", checkpoint };
}
