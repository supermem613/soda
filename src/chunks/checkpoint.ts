import { createHash } from "node:crypto";
import path from "node:path";
import { z } from "zod";
import type { JsonObject } from "../domain/json.js";
import type { OpenedFile, PendingChangelist } from "../domain/types.js";
import { isObjectOrNull } from "../domain/runtime-type.js";
import { SodaError } from "../errors.js";
import { splitLines } from "./lines.js";

export interface OwnershipClaim {
  id: string;
  cl: string;
}

export interface OwnershipBaseIdentity {
  commit: string | null;
  blob: string;
  digest: string;
}

interface RegionSpan {
  id: string;
  baseStart: number;
  baseLines: number;
  workStart: number;
  workLines: number;
}

export type OwnershipRegion =
  | (RegionSpan & { kind: "keep" })
  | (RegionSpan & { kind: "edit"; cl: string })
  | (RegionSpan & { kind: "unresolved"; claims: OwnershipClaim[] });

export interface TextOwnershipCheckpoint {
  kind: "text";
  baseIdentity: OwnershipBaseIdentity;
  base: string;
  work: string;
  regions: OwnershipRegion[];
  archive?: string;
  revision: string;
}

export interface UnresolvedFileCheckpoint {
  kind: "unresolved-file";
  baseIdentity: OwnershipBaseIdentity | null;
  base: string | null;
  work: string | null;
  claims: OwnershipClaim[];
  archive?: string;
  revision: string;
}

export type OwnershipCheckpoint = TextOwnershipCheckpoint | UnresolvedFileCheckpoint;

/** Transition frames reference the file's image pool. Revisions still cover decoded images. */
export type TransitionCheckpoint = OwnershipCheckpoint;

export interface OwnershipTransitionFile {
  path: string;
  depotPath: string;
  images: Record<string, string>;
  beforeCheckpoint: TransitionCheckpoint | null;
  afterCheckpoint: TransitionCheckpoint | null;
  beforeOwners: string[];
  afterOwners: string[];
  workBefore: string | null;
  afterFile?: OpenedFile;
  index?: OwnershipIndexDelta;
  write?: { before: string | null; after: string | null };
}

export interface OwnershipIndexEntry {
  mode: string;
  oid: string;
  stage: number;
}

export interface OwnershipIndexDelta {
  before: OwnershipIndexEntry[];
  after: OwnershipIndexEntry[];
}

export interface OwnershipTransition {
  version: 1;
  operationId: string;
  command: string;
  args: string[];
  sourcePending: string;
  stagedPending: string;
  head: { sha: string | null; ref: string | null };
  refs: Array<{ kind: "ref" | "detached-head"; name: string; before: string | null; after: string | null }>;
  operation?: { afterChangelists?: Record<string, Omit<PendingChangelist, "files">> };
  files: OwnershipTransitionFile[];
}

const identity = z.string().min(1);
const digest = z.string().regex(/^[0-9a-f]{64}$/);
const oid = z.string().regex(/^(?:[0-9a-f]{40}|[0-9a-f]{64})$/);
const baseIdentitySchema = z.object({ commit: oid.nullable(), blob: oid, digest }).strict();
const offset = z.number().int().nonnegative().refine(Number.isSafeInteger);
const image = z.string().refine((value) => Buffer.from(value, "base64").toString("base64") === value, "non-canonical base64");
function isRelativeArtifactPath(value: string): boolean {
  return value !== "." && !value.includes("\0") && !path.win32.parse(value).root && !path.posix.isAbsolute(value) &&
    !value.split(/[\\/]/).includes("..");
}
const archiveReference = identity.refine(isRelativeArtifactPath, "archive must be inside the workspace");
const claimSchema = z.object({ id: identity, cl: identity }).strict();
const claimsSchema = z.array(claimSchema).nonempty().refine(
  (claims) => new Set(claims.map((claim) => claim.id)).size === claims.length,
  "duplicate claim identity",
);
const span = {
  id: identity,
  baseStart: offset,
  baseLines: offset,
  workStart: offset,
  workLines: offset,
};
const regionSchema = z.discriminatedUnion("kind", [
  z.object({ ...span, kind: z.literal("keep") }).strict(),
  z.object({ ...span, kind: z.literal("edit"), cl: identity }).strict(),
  z.object({ ...span, kind: z.literal("unresolved"), claims: claimsSchema }).strict(),
]);
const textCheckpointSchema = z.object({
  kind: z.literal("text"),
  baseIdentity: baseIdentitySchema,
  base: image,
  work: image,
  regions: z.array(regionSchema),
  archive: archiveReference.optional(),
}).strict();
const unresolvedFileSchema = z.object({
  kind: z.literal("unresolved-file"),
  baseIdentity: baseIdentitySchema.nullable(),
  base: image.nullable(),
  work: image.nullable(),
  claims: claimsSchema,
  archive: archiveReference.optional(),
}).strict();
const checkpointDataSchema = z.discriminatedUnion("kind", [textCheckpointSchema, unresolvedFileSchema]);
const checkpointSchema = z.discriminatedUnion("kind", [
  textCheckpointSchema.extend({ revision: digest }),
  unresolvedFileSchema.extend({ revision: digest }),
]);
const frameSchema = z.discriminatedUnion("kind", [
  textCheckpointSchema.extend({ base: digest, work: digest, revision: digest }),
  unresolvedFileSchema.extend({ base: digest.nullable(), work: digest.nullable(), revision: digest }),
]);
const relativePath = identity.refine(isRelativeArtifactPath, "target must be inside the worktree");
const openedFileSchema = z.object({
  workspacePath: z.string(),
  depotPath: z.string(),
  action: z.enum(["edit", "add", "delete", "branch", "integrate"]),
  type: z.string(),
  haveRev: z.string(),
  openedAt: z.string(),
  auto: z.boolean().optional(),
}).strict();
const changelistMetadataSchema = z.object({
  description: z.string(),
  createdAt: z.string(),
  updatedAt: z.string(),
  blocks: z.array(z.object({
    op: z.literal("submit"),
    reason: z.string().nullable().optional(),
  }).strict()).optional(),
}).strict();
const indexEntrySchema = z.object({
  mode: z.string().regex(/^(?:100644|100755|120000|160000)$/),
  oid,
  stage: z.number().int().min(0).max(3).refine(Number.isSafeInteger),
}).strict();
const indexEntriesSchema = z.array(indexEntrySchema).refine(
  (entries) => new Set(entries.map((entry) => entry.stage)).size === entries.length,
  "duplicate index stage",
);
const transitionSchema = z.object({
  version: z.literal(1),
  operationId: identity,
  command: identity,
  args: z.array(z.string()),
  sourcePending: digest,
  stagedPending: digest,
  head: z.object({ sha: oid.nullable(), ref: identity.nullable() }).strict(),
  refs: z.array(z.object({
    kind: z.enum(["ref", "detached-head"]),
    name: identity,
    before: oid.nullable(),
    after: oid.nullable(),
  }).strict()),
  operation: z.object({
    afterChangelists: z.record(changelistMetadataSchema).optional(),
  }).strict().optional(),
  files: z.array(z.object({
    path: relativePath,
    depotPath: identity,
    images: z.record(digest, image),
    beforeCheckpoint: frameSchema.nullable(),
    afterCheckpoint: frameSchema.nullable(),
    beforeOwners: z.array(identity).refine(
      (owners) => new Set(owners).size === owners.length,
      "duplicate before owner",
    ),
    afterOwners: z.array(identity).refine(
      (owners) => new Set(owners).size === owners.length,
      "duplicate after owner",
    ),
    workBefore: digest.nullable(),
    afterFile: openedFileSchema.optional(),
    index: z.object({
      before: indexEntriesSchema,
      after: indexEntriesSchema,
    }).strict().optional(),
    write: z.object({ before: digest.nullable(), after: digest.nullable() }).strict().optional(),
  }).strict()),
}).strict();

function canonicalJson<TUnparsed>(value: TUnparsed): string {
  if (Array.isArray(value)) {
    return `[${value.map((entry) => canonicalJson(entry)).join(",")}]`;
  }
  if (value && isObjectOrNull(value)) {
    const entries = Object.entries(/* SAFETY: object narrowed above, and schema validation precedes hashing. */ value as JsonObject)
      .filter(([, entry]) => entry !== undefined)
      .sort(([left], [right]) => left < right ? -1 : left > right ? 1 : 0);
    return `{${entries.map(([key, entry]) => `${JSON.stringify(key)}:${canonicalJson(entry)}`).join(",")}}`;
  }
  return JSON.stringify(value);
}

function checkpointDigest(data: z.infer<typeof checkpointDataSchema>): string {
  return createHash("sha256").update(canonicalJson(data)).digest("hex");
}

function invalidCheckpoint(store: string, issues: string[]): never {
  throw new SodaError({
    code: "OWNERSHIP_STATE_INVALID",
    sdMessage: `${store}: invalid ownership checkpoint (${issues.join("; ")}).`,
    hint: "Run sd doctor. Restore the verified pending-state archive before retrying.",
    detail: { code: "OWNERSHIP_STATE_INVALID", store, issues },
  });
}

export function parseOwnershipCheckpoint<TUnparsed>(value: TUnparsed, store = "ownership checkpoint"): OwnershipCheckpoint {
  const parsed = checkpointSchema.safeParse(value);
  if (!parsed.success) {
    invalidCheckpoint(store, parsed.error.issues.map((issue) => `${issue.path.join(".")}: ${issue.message}`));
  }
  const checkpoint = parsed.data;
  const { revision, ...data } = checkpoint;
  if (checkpointDigest(data) !== revision) {
    invalidCheckpoint(store, ["checkpoint revision does not match its contents"]);
  }
  if (checkpoint.baseIdentity !== null) {
    if (checkpoint.base === null || createHash("sha256").update(Buffer.from(checkpoint.base, "base64")).digest("hex") !== checkpoint.baseIdentity.digest) {
      invalidCheckpoint(store, ["checkout-form base digest does not match its image"]);
    }
  }
  if (checkpoint.kind === "unresolved-file") {
    return checkpoint;
  }

  const base = splitLines(Buffer.from(checkpoint.base, "base64"));
  const work = splitLines(Buffer.from(checkpoint.work, "base64"));
  const identities = new Set<string>();
  let baseStart = 0;
  let workStart = 0;
  for (const region of checkpoint.regions) {
    if (identities.has(region.id)) {
      invalidCheckpoint(store, [`duplicate region identity ${region.id}`]);
    }
    identities.add(region.id);
    if (region.baseStart !== baseStart || region.workStart !== workStart) {
      invalidCheckpoint(store, [`region ${region.id} does not continue the ordered partition`]);
    }
    if (region.baseLines === 0 && region.workLines === 0) {
      invalidCheckpoint(store, [`region ${region.id} has no extent`]);
    }
    baseStart += region.baseLines;
    workStart += region.workLines;
    if (baseStart > base.length || workStart > work.length) {
      invalidCheckpoint(store, [`region ${region.id} exceeds its image`]);
    }
    if (region.kind === "keep") {
      const before = Buffer.concat(base.slice(region.baseStart, baseStart));
      const after = Buffer.concat(work.slice(region.workStart, workStart));
      if (!before.equals(after)) {
        invalidCheckpoint(store, [`keep region ${region.id} changes bytes`]);
      }
    }
  }
  if (baseStart !== base.length || workStart !== work.length) {
    invalidCheckpoint(store, ["region tape does not reconstruct the complete images"]);
  }
  return checkpoint;
}

export function createOwnershipCheckpoint<TUnparsed>(value: TUnparsed): OwnershipCheckpoint {
  const parsed = checkpointDataSchema.safeParse(value);
  if (!parsed.success) {
    invalidCheckpoint("ownership checkpoint", parsed.error.issues.map((issue) => `${issue.path.join(".")}: ${issue.message}`));
  }
  return parseOwnershipCheckpoint({ ...parsed.data, revision: checkpointDigest(parsed.data) });
}

function invalidTransition(store: string, issues: string[]): never {
  throw new SodaError({
    code: "OWNERSHIP_TRANSITION_INVALID",
    sdMessage: `${store}: invalid ownership transition (${issues.join("; ")}).`,
    hint: "Run sd recovery scan. Keep pending state and all recovery archives before retrying.",
    detail: { code: "OWNERSHIP_TRANSITION_INVALID", store, issues },
  });
}

export function parseOwnershipTransition<TUnparsed>(value: TUnparsed, store = "ownership transition"): OwnershipTransition {
  const parsed = transitionSchema.safeParse(value);
  if (!parsed.success) {
    invalidTransition(store, parsed.error.issues.map((issue) => `${issue.path.join(".")}: ${issue.message}`));
  }
  const transition = parsed.data;
  const paths = new Set<string>();
  const depots = new Set<string>();
  for (const file of transition.files) {
    const normalized = path.normalize(file.path);
    const key = process.platform === "win32" ? normalized.toLowerCase() : normalized;
    if (paths.has(key) || depots.has(file.depotPath)) {
      invalidTransition(store, [`repeated target ${file.path}`]);
    }
    paths.add(key);
    depots.add(file.depotPath);
    for (const [hash, bytes] of Object.entries(file.images)) {
      if (createHash("sha256").update(Buffer.from(bytes, "base64")).digest("hex") !== hash) {
        invalidTransition(store, [`${file.path}: image digest mismatch ${hash}`]);
      }
    }
    const imageAt = (hash: string | null): string | null => {
      if (hash === null) {
        return null;
      }
      const bytes = file.images[hash];
      if (bytes === undefined) {
        invalidTransition(store, [`${file.path}: missing image ${hash}`]);
      }
      return bytes;
    };
    for (const [phase, frame] of [["before", file.beforeCheckpoint], ["after", file.afterCheckpoint]] as const) {
      if (frame === null) {
        continue;
      }
      const base = imageAt(frame.base);
      const work = imageAt(frame.work);
      try {
        parseOwnershipCheckpoint({ ...frame, base, work }, `${store}:${file.path}:${phase}`);
      } catch (error) {
        if (error instanceof SodaError) {
          invalidTransition(store, [error.sdMessage]);
        }
        throw error;
      }
    }
    if (file.write !== undefined) {
      imageAt(file.write.before);
      imageAt(file.write.after);
      if (file.write.before !== file.workBefore) {
        invalidTransition(store, [`${file.path}: write pre-image does not match the observed work digest`]);
      }
    }
  }
  const refs = new Set<string>();
  for (const ref of transition.refs) {
    if ((ref.kind === "detached-head" && ref.name !== "HEAD") ||
      (ref.kind === "ref" && !ref.name.startsWith("refs/")) || refs.has(ref.name)) {
      invalidTransition(store, [`invalid or repeated ref target ${ref.name}`]);
    }
    refs.add(ref.name);
  }
  return transition;
}
