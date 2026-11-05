import { SodaError } from "../errors.js";
import { isBinary, resolveFileType } from "../domain/fileType.js";
import type { OpenedFile, PendingState } from "../domain/types.js";
import { projectCheckpointOwnership } from "./ownership.js";
import { readOwnershipResolution } from "./store.js";

/** Refuse before any selected file is changed when a split claim cannot be resolved. */
export function assertResolvedChunkOwnership(
  repoRoot: string,
  pending: PendingState,
  files: readonly OpenedFile[],
  cl?: string,
): void {
  for (const file of files) {
    if (pending.ownership?.[file.depotPath] === undefined) {
      continue;
    }
    const resolution = readOwnershipResolution(repoRoot, file.depotPath);
    if (cl !== undefined) {
      projectCheckpointOwnership(resolution, cl, "include");
    } else if (resolution.status === "unresolved") {
      throw new SodaError({
        code: "OWNERSHIP_UNRESOLVED",
        sdMessage: `soda: cannot resolve ownership for ${resolution.path}.`,
        detail: { code: "OWNERSHIP_UNRESOLVED", path: resolution.path, diagnostics: resolution.diagnostics },
        hint: "Inspect the full-file diff. Explicit whole-file assignment takes all edits.",
      });
    }
  }
}

/** Range ownership is valid only for an existing text edit, never a whole-file action. */
export function assertChunkableFile(abs: string, opened: OpenedFile | undefined, headBytes: Buffer | null): void {
  if ((opened && (opened.action !== "edit" || opened.type !== "text"))
    || resolveFileType(abs) !== "text" || (headBytes !== null && isBinary(headBytes))) {
    throw new SodaError({
      code: "CHUNK_UNSUPPORTED_FILE",
      sdMessage: `soda: chunk ranges require an existing text edit: ${abs}.`,
      detail: { code: "CHUNK_UNSUPPORTED_FILE" },
      hint: "Use 'sd assign' for supported whole-file changes. This takes all file edits. Soda cannot round-trip symlinks.",
    });
  }
}
