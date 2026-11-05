import { createHash, randomUUID } from "node:crypto";
import path from "node:path";
import { z } from "zod";
import { writeVerifiedStateSubset } from "../pack/stateSubset.js";
import { SodaError } from "../errors.js";
import { decodeArchive } from "../pack/zip.js";
import { fs } from "../platform/hostFs.js";
import { parseOwnershipCheckpoint, parseOwnershipTransition, type OwnershipCheckpoint } from "./checkpoint.js";

const manifestSchema = z.object({ kind: z.literal("soda-state-export"), version: z.literal(1) }).passthrough();
const evidenceSchema = z.object({ checkpoints: z.record(z.unknown()) }).strict();
const pendingEvidenceSchema = z.object({
  ownership: z.record(z.unknown()).optional(),
  transition: z.unknown().optional(),
  pending: z.unknown().optional(),
}).passthrough();
const archiveName = /^ownership-([0-9a-f]{64})\.dpk$/;

export async function ownershipStateEvidenceEntries(
  workspaceDir: string,
  pending: readonly Buffer[],
): Promise<Map<string, Buffer>> {
  return collectEvidenceEntries(pending, async (_archive, _entry, parts) => {
    const source = path.join(workspaceDir, ...parts);
    requireInsideWorkspace(workspaceDir, source);
    return fs.readFileSync(source);
  });
}

function invalidEvidence(archive: string, reason: string): never {
  throw new SodaError({
    code: "OWNERSHIP_EVIDENCE_INVALID",
    sdMessage: `soda: invalid ownership evidence ${archive}: ${reason}.`,
    hint: "Keep current pending state and work files. Restore the verified ownership evidence archive, then run sd doctor.",
    detail: { code: "OWNERSHIP_EVIDENCE_INVALID", archive, reason },
  });
}

function requireInsideWorkspace(workspaceDir: string, target: string): void {
  const relative = path.relative(path.resolve(workspaceDir), path.resolve(target));
  if (relative === ".." || relative.startsWith(`..${path.sep}`) || path.isAbsolute(relative)) {
    invalidEvidence(target, "path resolves outside the workspace");
  }
  let current = workspaceDir;
  for (const part of relative.split(path.sep).filter(Boolean)) {
    current = path.join(current, part);
    if (fs.lstatSync(current).isSymbolicLink()) {
      invalidEvidence(target, "archive paths must not follow symbolic links");
    }
  }
}

export async function validateImportedOwnershipEvidence(
  archiveEntries: ReadonlyMap<string, Buffer>,
  pending: readonly Buffer[],
): Promise<void> {
  await collectEvidenceEntries(pending, async (archive, entry) => {
    const bytes = archiveEntries.get(entry);
    if (bytes === undefined) {
      invalidEvidence(archive, "archive entry is missing from the imported state");
    }
    return bytes;
  });
}

export async function ownershipEvidenceEntries(
  workspaceDir: string,
  checkpoints: readonly OwnershipCheckpoint[],
): Promise<Map<string, Buffer>> {
  const references: string[] = [];
  for (const [index, checkpoint] of checkpoints.entries()) {
    try {
      const parsed = parseOwnershipCheckpoint(checkpoint, `ownership evidence:${index}`);
      if (parsed.archive !== undefined) {
        references.push(parsed.archive);
      }
    } catch (error) {
      invalidEvidence(`ownership evidence:${index}`, error instanceof Error ? error.message : String(error));
    }
  }
  return collectEvidenceEntries([], async (_archive, _entry, parts) => {
    const source = path.join(workspaceDir, ...parts);
    requireInsideWorkspace(workspaceDir, source);
    return fs.readFileSync(source);
  }, references);
}

type EvidenceResolver = (archive: string, entry: string, parts: string[]) => Promise<Buffer>;

async function collectEvidenceEntries(
  pending: readonly Buffer[],
  resolveArchive: EvidenceResolver,
  initialReferences?: readonly string[],
): Promise<Map<string, Buffer>> {
  const queue = [...(initialReferences ?? pendingOwnershipReferences(pending))];
  const entries = new Map<string, Buffer>();
  const visited = new Set<string>();
  for (let index = 0; index < queue.length; index += 1) {
    const archive = queue[index];
    let parts!: string[];
    let entry!: string;
    try {
      if (archive.includes("\0") || path.isAbsolute(archive) || path.win32.parse(archive).root !== "" ||
        archive.split(/[\\/]/).includes("..")) {
        invalidEvidence(archive, "archive path resolves outside the workspace");
      }
      parts = archive.split(/[\\/]/).filter((part) => part !== "" && part !== ".");
      if (parts.length === 0) {
        invalidEvidence(archive, "archive path is empty");
      }
      entry = `workspace/${parts.join("/")}`;
    } catch (error) {
      if (error instanceof SodaError && error.code === "OWNERSHIP_EVIDENCE_INVALID") {
        throw error;
      }
      invalidEvidence(archive, error instanceof Error ? error.message : String(error));
    }
    if (visited.has(entry)) {
      continue;
    }
    visited.add(entry);
    try {
      const digest = archiveName.exec(parts[parts.length - 1])?.[1];
      if (digest === undefined) {
        invalidEvidence(archive, "archive name does not bind its content digest");
      }
      const bytes = await resolveArchive(archive, entry, parts);
      if (createHash("sha256").update(bytes).digest("hex") !== digest) {
        invalidEvidence(archive, "archive content digest differs");
      }
      const contents = await decodeArchive(bytes, archive);
      const manifest = contents.get("manifest.json");
      const evidence = contents.get("ownership.json");
      if (manifest === undefined || evidence === undefined) {
        invalidEvidence(archive, "archive is missing its manifest or original checkpoints");
      }
      manifestSchema.parse(JSON.parse(manifest.toString("utf8")));
      const original = evidenceSchema.parse(JSON.parse(evidence.toString("utf8")));
      for (const [depotPath, value] of Object.entries(original.checkpoints)) {
        const checkpoint = parseOwnershipCheckpoint(value, `${archive}:${depotPath}`);
        if (checkpoint.archive !== undefined) {
          queue.push(checkpoint.archive);
        }
      }
      entries.set(entry, bytes);
    } catch (error) {
      if (error instanceof SodaError && error.code === "OWNERSHIP_EVIDENCE_INVALID") {
        throw error;
      }
      invalidEvidence(archive, error instanceof Error ? error.message : String(error));
    }
  }
  return entries;
}

function pendingOwnershipReferences(pending: readonly Buffer[]): string[] {
  const references: string[] = [];
  const snapshots = [...pending];
  for (const [index, bytes] of snapshots.entries()) {
    const source = `pending state ${index + 1}`;
    try {
      const snapshot = pendingEvidenceSchema.parse(JSON.parse(bytes.toString("utf8")));
      if (snapshot.pending !== undefined) {
        snapshots.push(Buffer.from(JSON.stringify(snapshot.pending)));
      }
      for (const [depotPath, value] of Object.entries(snapshot.ownership ?? {})) {
        const checkpoint = parseOwnershipCheckpoint(value, `${source}:${depotPath}`);
        if (checkpoint.archive !== undefined) {
          references.push(checkpoint.archive);
        }
      }
      if (snapshot.transition !== undefined) {
        const transition = parseOwnershipTransition(snapshot.transition, `${source}:transition`);
        for (const file of transition.files) {
          for (const frame of [file.beforeCheckpoint, file.afterCheckpoint]) {
            if (frame?.archive !== undefined) {
              references.push(frame.archive);
            }
          }
        }
      }
    } catch (error) {
      if (error instanceof SodaError && error.code === "OWNERSHIP_EVIDENCE_INVALID") {
        throw error;
      }
      invalidEvidence(source, error instanceof Error ? error.message : String(error));
    }
  }
  return references;
}

export async function writeOwnershipEvidence(
  ctx: Parameters<typeof writeVerifiedStateSubset>[0],
  checkpoints: Readonly<Record<string, OwnershipCheckpoint>>,
): Promise<string> {
  const snapshot = Object.fromEntries(Object.entries(checkpoints).map(([depotPath, checkpoint]) => [
    depotPath, parseOwnershipCheckpoint(checkpoint, `ownership evidence:${depotPath}`),
  ]));
  await ownershipEvidenceEntries(ctx.workspaceDir, Object.values(snapshot));
  const journal = path.join(ctx.workspaceDir, "journal");
  if (!fs.existsSync(journal)) {
    fs.mkdirSync(journal, { recursive: true });
  }
  requireInsideWorkspace(ctx.workspaceDir, journal);
  const temporary = path.join(journal, `ownership-${randomUUID()}.tmp.dpk`);
  fs.writeFileSync(temporary, Buffer.alloc(0), { flag: "wx" });
  try {
    // Original checkpoint references keep the evidence graph flat.
    const entries = new Map([["ownership.json", Buffer.from(JSON.stringify({ checkpoints: snapshot }) + "\n", "utf8")]]);
    await writeVerifiedStateSubset(ctx, temporary, entries, "preserve-original-ownership-evidence");
    const bytes = fs.readFileSync(temporary);
    const digest = createHash("sha256").update(bytes).digest("hex");
    const archive = `journal/ownership-${digest}.dpk`;
    const destination = path.join(ctx.workspaceDir, archive);
    if (fs.existsSync(destination)) {
      requireInsideWorkspace(ctx.workspaceDir, destination);
      if (!fs.readFileSync(destination).equals(bytes)) {
        throw new SodaError({ code: "OWNERSHIP_EVIDENCE_INVALID", sdMessage: `Ownership archive differs at ${destination}.` });
      }
    } else {
      fs.renameSync(temporary, destination);
    }
    return archive;
  } finally {
    if (fs.existsSync(temporary)) {
      fs.unlinkSync(temporary);
    }
  }
}
