import path from "node:path";
import { fs } from "../platform/hostFs.js";
import { resolveHaveBlob, worktreeForm } from "../git/materialize.js";
import type { PendingState } from "../domain/types.js";
import { createHash } from "node:crypto";
import { pendingPath } from "./paths.js";
import { readTextOwnershipSnapshot } from "../chunks/store.js";
import { projectCheckpointOwnership, resolveCheckpointOwnership, type OwnershipResolution } from "../chunks/ownership.js";
import { ownershipWorkDigest } from "../chunks/workDigest.js";
import { SodaError } from "../errors.js";

export interface PreparedShelfRestoration {
  pendingRevision: string;
  workDigests: ReadonlyMap<string, string | null>;
  ownership: ReadonlyMap<string, OwnershipResolution>;
  restored: ReadonlyMap<string, Buffer>;
}

export async function prepareShelfRestoration(
  ctx: { repoRoot: string; workspaceDir: string; wtName: string },
  pending: PendingState,
  cl: string,
): Promise<PreparedShelfRestoration> {
  const pendingRevision = createHash("sha256").update(fs.readFileSync(pendingPath(ctx.workspaceDir, ctx.wtName))).digest("hex");
  const workDigests = new Map<string, string | null>();
  const ownership = new Map<string, OwnershipResolution>();
  const restored = new Map<string, Buffer>();
  for (const file of pending.changelists[cl]?.files ?? []) {
    if (pending.ownership?.[file.depotPath] !== undefined) {
      const snapshot = readTextOwnershipSnapshot(ctx, file.depotPath);
      if (snapshot.input.pendingRevision !== pendingRevision) {
        throw new SodaError({ code: "OWNERSHIP_CHANGED", sdMessage: "Shelf ownership source changed during preparation." });
      }
      const resolution = resolveCheckpointOwnership(snapshot.input);
      ownership.set(file.depotPath, resolution);
      restored.set(resolution.path, projectCheckpointOwnership(resolution, cl, "exclude"));
      workDigests.set(file.workspacePath, createHash("sha256").update(resolution.work).digest("hex"));
    } else {
      workDigests.set(file.workspacePath, await ownershipWorkDigest(file.workspacePath));
    }
  }
  return { pendingRevision, workDigests, ownership, restored };
}

/**
 * Repo-relative paths in `cl` whose working-tree bytes do NOT match the have-rev
 * that `sd shelf save` restores them to. An empty result means the one-way
 * transform left a clean tree.
 *
 * Save promises to drain a change AND return every file it touched to its
 * committed have-rev. A restore write can be reported as applied while the
 * worktree still holds the pre-revert bytes under extreme IO contention, which
 * would silently leave the tree half-transformed even though the work is safely
 * archived. Recomputing the expected restored bytes here lets save turn that
 * silent state into a loud, recoverable failure instead of reporting a clean
 * result it did not deliver.
 *
 * Shared files are checked against the excluding-CL image captured before save.
 */
export function collectUnrestoredPaths(
  pending: PendingState, cl: string, repoRoot: string, restored?: ReadonlyMap<string, Buffer>,
): string[] {
  const files = pending.changelists[cl]?.files ?? [];
  const unrestored: string[] = [];
  for (const f of files) {
    const rel = path.relative(repoRoot, f.workspacePath).split(path.sep).join("/");
    if (pending.ownership?.[f.depotPath] !== undefined) {
      const expected = restored?.get(rel);
      try {
        if (expected === undefined || !expected.equals(fs.readFileSync(f.workspacePath))) {
          unrestored.push(rel);
        }
      } catch {
        unrestored.push(rel);
      }
      continue;
    }
    if (f.action === "add") {
      // Reverting an add unlinks the file; a lingering file is a failed revert.
      if (fs.existsSync(f.workspacePath)) {
        unrestored.push(rel);
      }
      continue;
    }
    if (!f.haveRev || f.haveRev === "0") {
      continue;
    }
    // An unresolvable have-revision must fail loudly. Save promises it restored
    // every file to committed content, so a have-revision naming no committed
    // content cannot be reported as a clean result.
    let blobSha: string;
    try {
      blobSha = resolveHaveBlob(f.haveRev, rel, repoRoot);
    } catch {
      unrestored.push(rel);
      continue;
    }
    let expected: Buffer;
    try {
      expected = worktreeForm(repoRoot, rel, { blobSha });
    } catch {
      // Save cannot certify restored content it could not materialize so an
      // unreadable have-revision is reported rather than passed as clean.
      unrestored.push(rel);
      continue;
    }
    let actual: Buffer;
    try {
      actual = fs.readFileSync(f.workspacePath);
    } catch {
      unrestored.push(rel);
      continue;
    }
    if (!expected.equals(actual)) {
      unrestored.push(rel);
    }
  }
  return unrestored;
}
