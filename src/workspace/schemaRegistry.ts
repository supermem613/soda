import path from "node:path";
import { fs } from "../platform/hostFs.js";
import { SodaError } from "../errors.js";
import type { JsonObject } from "../domain/json.js";
import { isObjectOrNull, isRuntimeNumber } from "../domain/runtime-type.js";

export type PersistentStoreScope = "profile" | "workspace" | "worktree" | "external";
export type PersistentStorePathKind = "json-file" | "plain-file" | "directory" | "archive" | "external-artifact";
export type PersistentStoreMatchMode = "exact" | "prefix" | "custom";
export type PersistentStoreClassification = "durable" | "derived-discardable" | "append-only-log" | "ephemeral" | "retired";
export type PersistentStoreReadPolicy = "doctor-fix" | "current-only" | "best-effort" | "opaque";
export type PersistentStoreCriticality = "critical" | "important" | "supporting" | "derived";
export type PersistentStoreDoctorAction = "migrate" | "repair" | "rebuild" | "prune" | "manual" | "none";
export type PersistentStoreSchemaStatus = "absent" | "current" | "legacy" | "future" | "mixed" | "unversioned" | "unreadable";

export interface PersistentStoreContext {
  repoRoot?: string;
  workspaceDir?: string;
  wtName?: string;
  homeDir?: string;
}

export interface PersistentStoreInspection {
  storeId: string;
  status: PersistentStoreSchemaStatus;
  path: string | null;
  detectedVersion: number | null;
  currentVersion: number | null;
  schemaField: string | null;
  detail: string;
}

export interface PersistentStoreMigrationResult {
  changed: boolean;
  detail: string;
  path: string | null;
  archive?: string;
}

export interface PersistentStoreDescriptor {
  id: string;
  title: string;
  scope: PersistentStoreScope;
  pathKind: PersistentStorePathKind;
  matchMode: PersistentStoreMatchMode;
  schemaField: string | null;
  currentVersion: number | null;
  minReadableVersion: number | null;
  minWritableVersion: number | null;
  criticality: PersistentStoreCriticality;
  classification: PersistentStoreClassification;
  readPolicy: PersistentStoreReadPolicy;
  lockDomain: string;
  doctorAction: PersistentStoreDoctorAction;
  resolvePaths: (ctx: PersistentStoreContext) => string[];
  ownsPath?: (candidatePath: string, ctx: PersistentStoreContext) => boolean;
  inspect: (ctx: PersistentStoreContext) => PersistentStoreInspection;
  migrate?: (ctx: PersistentStoreContext) => PersistentStoreMigrationResult;
}

function normalizeComparablePath(p: string): string {
  const resolved = path.resolve(p);
  return process.platform === "win32" ? resolved.toLowerCase() : resolved;
}

function parseJsonFile(filePath: string): { ok: true; value: unknown } | { ok: false; detail: string } {
  try {
    return { ok: true, value: /* SAFETY: asserted as unknown. */ JSON.parse(fs.readFileSync(filePath, "utf8")) as unknown };
  } catch (err) {
    return {
      ok: false,
      detail: `persistent state ${filePath} is unreadable (${(/* SAFETY: asserted as Error. */ err as Error).message}). Restore it from backup or repair it before continuing.`,
    };
  }
}

function numericVersion<TUnparsed>(raw: TUnparsed): number | null {
  return isRuntimeNumber(raw) && Number.isFinite(raw) ? raw : null;
}

function isRecord<TUnparsed>(value: TUnparsed): value is TUnparsed & JsonObject {
  return Boolean(value) && isObjectOrNull(value) && !Array.isArray(value);
}

export interface InspectVersionedJsonFileOptions {
  storeId: string;
  title: string;
  filePath: string;
  schemaField: string;
  currentVersion: number;
  minReadableVersion?: number;
  missingFieldStatus?: Extract<PersistentStoreSchemaStatus, "legacy" | "mixed" | "unreadable">;
}

export function inspectVersionedJsonFile(opts: InspectVersionedJsonFileOptions): PersistentStoreInspection {
  if (!fs.existsSync(opts.filePath)) {
    return {
      storeId: opts.storeId,
      status: "absent",
      path: opts.filePath,
      detectedVersion: null,
      currentVersion: opts.currentVersion,
      schemaField: opts.schemaField,
      detail: `${opts.title} is absent.`,
    };
  }
  const parsed = parseJsonFile(opts.filePath);
  if (!parsed.ok) {
    return {
      storeId: opts.storeId,
      status: "unreadable",
      path: opts.filePath,
      detectedVersion: null,
      currentVersion: opts.currentVersion,
      schemaField: opts.schemaField,
      detail: parsed.detail,
    };
  }
  if (!isRecord(parsed.value)) {
    return {
      storeId: opts.storeId,
      status: opts.missingFieldStatus ?? "unreadable",
      path: opts.filePath,
      detectedVersion: null,
      currentVersion: opts.currentVersion,
      schemaField: opts.schemaField,
      detail: `${opts.title} at ${opts.filePath} must contain a JSON object with ${opts.schemaField}.`,
    };
  }
  const version = numericVersion(parsed.value[opts.schemaField]);
  if (version === null) {
    const status = opts.missingFieldStatus ?? "legacy";
    return {
      storeId: opts.storeId,
      status,
      path: opts.filePath,
      detectedVersion: null,
      currentVersion: opts.currentVersion,
      schemaField: opts.schemaField,
      detail: `${opts.title} at ${opts.filePath} is missing ${opts.schemaField}.`,
    };
  }
  if (version > opts.currentVersion) {
    return {
      storeId: opts.storeId,
      status: "future",
      path: opts.filePath,
      detectedVersion: version,
      currentVersion: opts.currentVersion,
      schemaField: opts.schemaField,
      detail: `${opts.title} at ${opts.filePath} is schema version ${version}, but this soda speaks version ${opts.currentVersion}.`,
    };
  }
  const minReadable = opts.minReadableVersion ?? opts.currentVersion;
  if (version < minReadable || version < opts.currentVersion) {
    return {
      storeId: opts.storeId,
      status: "legacy",
      path: opts.filePath,
      detectedVersion: version,
      currentVersion: opts.currentVersion,
      schemaField: opts.schemaField,
      detail: `${opts.title} at ${opts.filePath} uses legacy schema version ${version}.`,
    };
  }
  return {
    storeId: opts.storeId,
    status: "current",
    path: opts.filePath,
    detectedVersion: version,
    currentVersion: opts.currentVersion,
    schemaField: opts.schemaField,
    detail: `${opts.title} at ${opts.filePath} is schema version ${version}.`,
  };
}

export function inspectOpaqueStore(
  storeId: string,
  title: string,
  storePath: string,
): PersistentStoreInspection {
  return {
    storeId,
    status: fs.existsSync(storePath) ? "unversioned" : "absent",
    path: storePath,
    detectedVersion: null,
    currentVersion: null,
    schemaField: null,
    detail: fs.existsSync(storePath)
      ? `${title} exists at ${storePath}.`
      : `${title} is absent.`,
  };
}

export function matchPersistentStorePath(
  descriptor: PersistentStoreDescriptor,
  candidatePath: string,
  ctx: PersistentStoreContext,
): boolean {
  if (!candidatePath) {
    return false;
  }
  if (descriptor.ownsPath) {
    return descriptor.ownsPath(candidatePath, ctx);
  }
  const normalizedCandidate = normalizeComparablePath(candidatePath);
  const resolved = descriptor.resolvePaths(ctx)
    .map((entry) => entry && normalizeComparablePath(entry))
    .filter((entry): entry is string => Boolean(entry));
  if (descriptor.matchMode === "exact") {
    return resolved.some((entry) => entry === normalizedCandidate);
  }
  if (descriptor.matchMode === "prefix") {
    return resolved.some((entry) => normalizedCandidate === entry || normalizedCandidate.startsWith(`${entry}${path.sep}`));
  }
  return false;
}

export function findPersistentStoreForPath(
  descriptors: readonly PersistentStoreDescriptor[],
  candidatePath: string,
  ctx: PersistentStoreContext,
): PersistentStoreDescriptor | null {
  let best: { descriptor: PersistentStoreDescriptor; specificity: number } | null = null;
  for (const descriptor of descriptors) {
    if (!matchPersistentStorePath(descriptor, candidatePath, ctx)) {
      continue;
    }
    const specificity = descriptor.resolvePaths(ctx)
      .map((entry) => entry.length)
      .reduce((max, length) => (length > max ? length : max), 0);
    if (!best || specificity > best.specificity) {
      best = { descriptor, specificity };
    }
  }
  return best?.descriptor ?? null;
}

export function assertRegisteredPersistentWriteTarget(
  descriptors: readonly PersistentStoreDescriptor[],
  candidatePath: string,
  ctx: PersistentStoreContext,
): PersistentStoreDescriptor {
  const descriptor = findPersistentStoreForPath(descriptors, candidatePath, ctx);
  if (!descriptor) {
    throw new SodaError({
      sdMessage: `persistent state registry rejected unregistered durable store: ${candidatePath}.`,
      hint: "Register the store with an explicit policy before writing durable soda state, then run `sd doctor fix` if existing state needs repair.",
    });
  }
  return descriptor;
}

export function assertCurrentPersistentStore(
  descriptor: PersistentStoreDescriptor,
  ctx: PersistentStoreContext,
): PersistentStoreInspection {
  const inspection = descriptor.inspect(ctx);
  if (
    descriptor.readPolicy !== "doctor-fix"
    && descriptor.readPolicy !== "current-only"
  ) {
    return inspection;
  }
  if (inspection.status === "absent" || inspection.status === "current" || inspection.status === "unversioned") {
    return inspection;
  }
  if (inspection.status === "legacy" || inspection.status === "mixed") {
    const hint = descriptor.doctorAction === "migrate"
      ? `Run \`sd doctor fix\` to migrate ${descriptor.title.toLowerCase()} before running other commands.`
      : descriptor.doctorAction === "repair"
        ? `Run \`sd doctor fix\` to repair ${descriptor.title.toLowerCase()} before running other commands.`
        : `Repair or recreate ${descriptor.title.toLowerCase()} before running other commands.`;
    throw new SodaError({
      sdMessage: `soda: ${descriptor.title} uses legacy schema state${inspection.detectedVersion === null ? "" : ` version ${inspection.detectedVersion}`}.`,
      hint,
    });
  }
  if (inspection.status === "future") {
    throw new SodaError({
      sdMessage: inspection.detail,
      hint: "Upgrade soda; it will not silently misread newer persistent state.",
    });
  }
  throw new SodaError({ sdMessage: inspection.detail });
}
