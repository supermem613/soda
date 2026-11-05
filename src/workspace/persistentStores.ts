import path from "node:path";
import { fs } from "../platform/hostFs.js";
import { SodaError } from "../errors.js";
import { CONFIG_VERSION } from "../config/schema.js";
import { profileConfigPath, profileDir, profileSidequestsRegistryPath, profileSidequestsRoot, workspaceConfigPath } from "../config/paths.js";
import { perfTogglePath } from "../dev/perfToggle.js";
import { vdiffBrowserProfileDir } from "../vdiff/profile.js";
import { readStreams, inspectStreamsFile } from "./streams.js";
import {
  carryGuardDir,
  carryJournalPath,
  conflictsPath,
  counterPath,
  gitInterlockHooksDir,
  mergeTransactionPath,
  metaPath,
  pendingPath,
  resolutionCachePath,
  scratchIndexPath,
  shelvesRoot,
  statePath,
  streamsPath,
  submitAtomicDir,
  unsubmitGuardDir,
  worktreesRoot,
  worktreeDir,
  reviewSessionsRoot,
} from "./paths.js";
import { writeJsonAtomic } from "./pending.js";
import {
  type PersistentStoreClassification,
  type PersistentStoreContext,
  type PersistentStoreDescriptor,
  type PersistentStoreDoctorAction,
  type PersistentStoreInspection,
  type PersistentStoreMigrationResult,
  type PersistentStorePathKind,
  type PersistentStoreScope,
  assertCurrentPersistentStore,
  assertRegisteredPersistentWriteTarget,
  findPersistentStoreForPath,
  inspectOpaqueStore,
  inspectVersionedJsonFile,
} from "./schemaRegistry.js";
import type { JsonObject } from "../domain/json.js";
import { isObjectOrNull } from "../domain/runtime-type.js";

const STREAMS_SCHEMA_VERSION = 4;
const CONFLICTS_VERSION = 3;
const RESOLUTION_CACHE_VERSION = 2;
const PENDING_VERSION = 3;
const STATE_VERSION = 1;
const SIDEQUESTS_VERSION = 2;
const MERGE_TRANSACTION_VERSION = 2;
const CARRY_JOURNAL_VERSION = 2;
const PERF_TOGGLE_VERSION = 1;
const UNDO_HISTORY_VERSION = 1;

export interface RegisteredTempResidue {
  path: string;
  descriptorId: string;
}

function firstPath(paths: string[]): string | null {
  return paths[0] ?? null;
}

type GroupedPersistentStoreDescriptor = {
  descriptor: PersistentStoreDescriptor;
  ownsPath: (candidatePath: string, ctx: PersistentStoreContext) => boolean;
};

export function discoverRegisteredTempResidue(ctx: PersistentStoreContext): RegisteredTempResidue[] {
  const residues = new Map<string, RegisteredTempResidue>();
  const parentGroups = new Map<string, { parentDir: string; descriptors: GroupedPersistentStoreDescriptor[] }>();

  for (const descriptor of persistentStoreDescriptors) {
    if (descriptor.classification !== "ephemeral" || descriptor.doctorAction === "none") {
      continue;
    }
    if (descriptor.matchMode !== "custom") {
      continue;
    }
    const ownsPath = descriptor.ownsPath;
    if (!ownsPath) {
      continue;
    }
    const representativePaths = descriptor.resolvePaths(ctx);
    const representativePath = firstPath(representativePaths);
    if (!representativePath) {
      continue;
    }
    const parentDir = path.dirname(representativePath);
    if (!fs.existsSync(parentDir)) {
      continue;
    }
    const normalizedParentDir = normalizeComparablePath(parentDir);
    const existingGroup = parentGroups.get(normalizedParentDir);
    const groupedDescriptor: GroupedPersistentStoreDescriptor = {
      descriptor,
      ownsPath,
    };
    if (existingGroup) {
      existingGroup.descriptors.push(groupedDescriptor);
    } else {
      parentGroups.set(normalizedParentDir, { parentDir, descriptors: [groupedDescriptor] });
    }
  }

  for (const { parentDir, descriptors } of parentGroups.values()) {
    const entries = fs.readdirSync(parentDir, { withFileTypes: true });
    for (const entry of entries) {
      if (!entry.isFile()) {
        continue;
      }
      const candidatePath = path.join(parentDir, entry.name);
      for (const groupedDescriptor of descriptors) {
        if (!groupedDescriptor.ownsPath(candidatePath, ctx)) {
          continue;
        }
        const normalizedPath = normalizeComparablePath(candidatePath);
        if (!residues.has(normalizedPath)) {
          residues.set(normalizedPath, { path: candidatePath, descriptorId: groupedDescriptor.descriptor.id });
        }
      }
    }
  }
  return Array.from(residues.values());
}

function workspaceRepoIdPath(workspaceDir: string): string {
  return path.join(workspaceDir, "repo-id");
}

function workspaceJournalDir(workspaceDir: string): string {
  return path.join(workspaceDir, "journal");
}

function workspaceUndoHistoryPath(workspaceDir: string): string {
  return path.join(workspaceDir, "journal", "undo", "history.json");
}

function workspaceUndoSnapshotsRoot(workspaceDir: string): string {
  return path.join(workspaceDir, "journal", "undo", "snapshots");
}

function workspacePerfReportsDir(workspaceDir: string): string {
  return path.join(workspaceDir, "perf");
}

function profilePerfReportsDir(homeDir?: string): string {
  return path.join(profileDir(homeDir), "perf");
}

function workspaceVdiffDir(workspaceDir: string): string {
  return path.join(workspaceDir, "vdiff");
}

function workspaceGitInfoExcludePath(repoRoot: string): string {
  return path.join(repoRoot, ".git", "info", "exclude");
}

function profileJournalDir(homeDir?: string): string {
  return path.join(profileDir(homeDir), "journal");
}

function normalizeComparablePath(filePath: string): string {
  const resolved = path.resolve(filePath);
  return process.platform === "win32" ? resolved.toLowerCase() : resolved;
}

function ownsExactPath(candidatePath: string, expectedPath: string): boolean {
  return normalizeComparablePath(candidatePath) === normalizeComparablePath(expectedPath);
}

function ownsAtomicTempFile(candidatePath: string, storePath: string): boolean {
  const expectedDir = normalizeComparablePath(path.dirname(storePath));
  if (normalizeComparablePath(path.dirname(candidatePath)) !== expectedDir) {
    return false;
  }
  const basename = path.basename(storePath);
  const escapedBasename = basename.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  return new RegExp(`^${escapedBasename}\\.tmp\\.\\d+\\.\\d+$`).test(path.basename(candidatePath));
}

function ownsShelfTempArchive(candidatePath: string, shelvesDir: string): boolean {
  const expectedDir = normalizeComparablePath(shelvesDir);
  if (normalizeComparablePath(path.dirname(candidatePath)) !== expectedDir) {
    return false;
  }
  return /^[^/\\]+\.dpk\..+\.(tmp|bak)$/.test(path.basename(candidatePath));
}

function customOpaqueDescriptor(args: {
  id: string;
  title: string;
  scope: PersistentStoreScope;
  pathKind: PersistentStorePathKind;
  lockDomain: string;
  resolvePaths: (ctx: PersistentStoreContext) => string[];
  ownsPath: (candidatePath: string, ctx: PersistentStoreContext) => boolean;
  classification?: PersistentStoreClassification;
  doctorAction?: PersistentStoreDoctorAction;
}): PersistentStoreDescriptor {
  return opaqueDescriptor({
    id: args.id,
    title: args.title,
    scope: args.scope,
    pathKind: args.pathKind,
    matchMode: "custom",
    schemaField: null,
    currentVersion: null,
    minReadableVersion: null,
    minWritableVersion: null,
    criticality: "supporting",
    classification: args.classification ?? "ephemeral",
    readPolicy: "opaque",
    lockDomain: args.lockDomain,
    doctorAction: args.doctorAction ?? "manual",
    resolvePaths: args.resolvePaths,
    ownsPath: args.ownsPath,
  });
}

function externalArtifactInspection(id: string, detail: string): PersistentStoreInspection {
  return {
    storeId: id,
    status: "absent",
    path: null,
    detectedVersion: null,
    currentVersion: null,
    schemaField: null,
    detail,
  };
}

function unresolvedInspection(descriptor: Pick<PersistentStoreDescriptor, "id" | "title" | "currentVersion" | "schemaField">): PersistentStoreInspection {
  return {
    storeId: descriptor.id,
    status: "absent",
    path: null,
    detectedVersion: null,
    currentVersion: descriptor.currentVersion,
    schemaField: descriptor.schemaField,
    detail: `${descriptor.title} is not addressable in this context.`,
  };
}

function readJson(filePath: string) {
  return JSON.parse(fs.readFileSync(filePath, "utf8"));
}

function isRecord<TUnparsed>(value: TUnparsed): value is TUnparsed & JsonObject {
  return Boolean(value) && isObjectOrNull(value) && !Array.isArray(value);
}

function versionedJsonDescriptor(
  descriptor: Omit<PersistentStoreDescriptor, "inspect">,
): PersistentStoreDescriptor {
  return {
    ...descriptor,
    inspect(ctx) {
      const storePath = firstPath(descriptor.resolvePaths(ctx));
      if (!storePath) {
        return unresolvedInspection(descriptor);
      }
      return inspectVersionedJsonFile({
        storeId: descriptor.id,
        title: descriptor.title,
        filePath: storePath,
        schemaField: descriptor.schemaField ?? "version",
        currentVersion: descriptor.currentVersion ?? 0,
        minReadableVersion: descriptor.minReadableVersion ?? descriptor.currentVersion ?? 0,
        missingFieldStatus: descriptor.readPolicy === "doctor-fix" ? "legacy" : "unreadable",
      });
    },
  };
}

function opaqueDescriptor(
  descriptor: Omit<PersistentStoreDescriptor, "inspect">,
): PersistentStoreDescriptor {
  return {
    ...descriptor,
    inspect(ctx) {
      const storePath = firstPath(descriptor.resolvePaths(ctx));
      if (!storePath) {
        return unresolvedInspection(descriptor);
      }
      return inspectOpaqueStore(descriptor.id, descriptor.title, storePath);
    },
  };
}

function migrateStreamsStore(ctx: PersistentStoreContext): PersistentStoreMigrationResult {
  if (!ctx.workspaceDir || !ctx.wtName) {
    return { changed: false, detail: "streams store is not addressable in this context.", path: null };
  }
  const filePath = streamsPath(ctx.workspaceDir);
  const before = inspectStreamsStore(ctx);
  if (before.status === "absent" || before.status === "current") {
    return { changed: false, detail: before.detail, path: filePath };
  }
  readStreams(ctx.workspaceDir, { wtName: ctx.wtName, ensureDefaultStream: true, migrate: true });
  return { changed: true, detail: `migrated streams store to schema version ${STREAMS_SCHEMA_VERSION}.`, path: filePath };
}

function migrateConflicts(ctx: PersistentStoreContext): PersistentStoreMigrationResult {
  if (!ctx.workspaceDir || !ctx.wtName) {
    return { changed: false, detail: "conflicts store is not addressable in this context.", path: null };
  }
  const filePath = conflictsPath(ctx.workspaceDir, ctx.wtName);
  if (!fs.existsSync(filePath)) {
    return { changed: false, detail: "conflicts store is absent.", path: filePath };
  }
  const parsed = readJson(filePath);
  if (!isRecord(parsed) || !Array.isArray(parsed.conflicts)) {
    throw new Error(`workspace conflicts store ${filePath} is unreadable and cannot be migrated automatically.`);
  }
  writeJsonAtomic(filePath, { version: CONFLICTS_VERSION, conflicts: parsed.conflicts });
  return { changed: true, detail: `migrated conflicts store to version ${CONFLICTS_VERSION}.`, path: filePath };
}

function namespaceResolutionEntries(entries: JsonObject) {
  const next: JsonObject = {};
  for (const [key, value] of Object.entries(entries)) {
    const normalizedKey = key.startsWith("file:") || key.startsWith("chunk:") ? key : `file:${key}`;
    next[normalizedKey] = value;
  }
  return next;
}

function migrateResolutionCache(ctx: PersistentStoreContext): PersistentStoreMigrationResult {
  if (!ctx.workspaceDir) {
    return { changed: false, detail: "resolution cache is not addressable in this context.", path: null };
  }
  const filePath = resolutionCachePath(ctx.workspaceDir);
  if (!fs.existsSync(filePath)) {
    return { changed: false, detail: "resolution cache is absent.", path: filePath };
  }
  const parsed = readJson(filePath);
  if (!isRecord(parsed) || !isRecord(parsed.entries)) {
    throw new Error(`workspace resolution cache ${filePath} is unreadable and cannot be migrated automatically.`);
  }
  writeJsonAtomic(filePath, {
    version: RESOLUTION_CACHE_VERSION,
    entries: namespaceResolutionEntries(parsed.entries),
  });
  return { changed: true, detail: `migrated resolution cache to version ${RESOLUTION_CACHE_VERSION}.`, path: filePath };
}

function migratePending(ctx: PersistentStoreContext): PersistentStoreMigrationResult {
  if (!ctx.workspaceDir || !ctx.wtName) {
    return { changed: false, detail: "pending changelists are not addressable in this context.", path: null };
  }
  const filePath = pendingPath(ctx.workspaceDir, ctx.wtName);
  if (!fs.existsSync(filePath)) {
    return { changed: false, detail: "pending changelists are absent.", path: filePath };
  }
  throw new SodaError({
    code: "PENDING_SCHEMA_UNSUPPORTED",
    sdMessage: "Pending ownership migration requires a verified recovery archive.",
    hint: "Run sd doctor fix with the upgraded Soda CLI.",
  });
}

function migrateCarry(ctx: PersistentStoreContext): PersistentStoreMigrationResult {
  if (!ctx.workspaceDir || !ctx.wtName) {
    return { changed: false, detail: "carry journal is not addressable in this context.", path: null };
  }
  const filePath = carryJournalPath(ctx.workspaceDir, ctx.wtName);
  if (!fs.existsSync(filePath)) {
    return { changed: false, detail: "carry journal is absent.", path: filePath };
  }
  throw new SodaError({
    code: "CARRY_SCHEMA_UNSUPPORTED",
    sdMessage: "Carry ownership migration requires a verified recovery archive.",
    hint: "Run sd doctor fix with the upgraded Soda CLI.",
    detail: { code: "CARRY_SCHEMA_UNSUPPORTED", store: filePath },
  });
}

function inspectStreamsStore(ctx: PersistentStoreContext): PersistentStoreInspection {
  if (!ctx.workspaceDir) {
    return {
      storeId: "workspace-streams",
      status: "absent",
      path: null,
      detectedVersion: null,
      currentVersion: STREAMS_SCHEMA_VERSION,
      schemaField: "schemaVersion",
      detail: "workspace streams are not addressable in this context.",
    };
  }
  const descriptor = persistentStoreDescriptor("workspace-streams");
  const filePath = streamsPath(ctx.workspaceDir);
  const info = inspectStreamsFile(ctx.workspaceDir);
  if (info.parsed === null) {
    return {
      storeId: descriptor.id,
      status: "absent",
      path: filePath,
      detectedVersion: null,
      currentVersion: STREAMS_SCHEMA_VERSION,
      schemaField: descriptor.schemaField,
      detail: "workspace streams store is absent.",
    };
  }
  if (info.legacySchemaVersion === null) {
    return {
      storeId: descriptor.id,
      status: "current",
      path: filePath,
      detectedVersion: STREAMS_SCHEMA_VERSION,
      currentVersion: STREAMS_SCHEMA_VERSION,
      schemaField: descriptor.schemaField,
      detail: `workspace streams store is schema version ${STREAMS_SCHEMA_VERSION}.`,
    };
  }
  const record = info.parsed;
  const hasVersion = Object.prototype.hasOwnProperty.call(record, "version");
  const hasSchemaVersion = Object.prototype.hasOwnProperty.call(record, "schemaVersion");
  if (info.legacySchemaVersion > STREAMS_SCHEMA_VERSION) {
    return {
      storeId: descriptor.id,
      status: "future",
      path: filePath,
      detectedVersion: info.legacySchemaVersion,
      currentVersion: STREAMS_SCHEMA_VERSION,
      schemaField: descriptor.schemaField,
      detail: `workspace streams store is schema version ${info.legacySchemaVersion}, but this soda speaks version ${STREAMS_SCHEMA_VERSION}.`,
    };
  }
  return {
    storeId: descriptor.id,
    status: hasVersion && hasSchemaVersion ? "mixed" : "legacy",
    path: filePath,
    detectedVersion: info.legacySchemaVersion,
    currentVersion: STREAMS_SCHEMA_VERSION,
    schemaField: descriptor.schemaField,
    detail: hasVersion && hasSchemaVersion
      ? `workspace streams store mixes legacy and current schema markers at ${filePath}.`
      : `workspace streams store uses legacy schema version ${info.legacySchemaVersion}.`,
  };
}

export const persistentStoreDescriptors: readonly PersistentStoreDescriptor[] = [
  versionedJsonDescriptor({
    id: "profile-config",
    title: "profile config",
    scope: "profile",
    pathKind: "json-file",
    matchMode: "exact",
    schemaField: "version",
    currentVersion: CONFIG_VERSION,
    minReadableVersion: CONFIG_VERSION,
    minWritableVersion: CONFIG_VERSION,
    criticality: "important",
    classification: "durable",
    readPolicy: "current-only",
    lockDomain: "profile",
    doctorAction: "manual",
    resolvePaths: (ctx) => (ctx.homeDir ? [profileConfigPath(ctx.homeDir)] : []),
  }),
  versionedJsonDescriptor({
    id: "profile-sidequests-registry",
    title: "global sidequest registry",
    scope: "profile",
    pathKind: "json-file",
    matchMode: "exact",
    schemaField: "version",
    currentVersion: SIDEQUESTS_VERSION,
    minReadableVersion: SIDEQUESTS_VERSION,
    minWritableVersion: SIDEQUESTS_VERSION,
    criticality: "critical",
    classification: "durable",
    readPolicy: "current-only",
    lockDomain: "profile",
    doctorAction: "manual",
    resolvePaths: (ctx) => (ctx.homeDir ? [profileSidequestsRegistryPath(ctx.homeDir)] : []),
  }),
  opaqueDescriptor({
    id: "profile-sidequest-root",
    title: "profile sidequest root",
    scope: "profile",
    pathKind: "directory",
    matchMode: "prefix",
    schemaField: null,
    currentVersion: null,
    minReadableVersion: null,
    minWritableVersion: null,
    criticality: "supporting",
    classification: "ephemeral",
    readPolicy: "opaque",
    lockDomain: "profile",
    doctorAction: "repair",
    resolvePaths: (ctx) => (ctx.homeDir ? [profileSidequestsRoot(ctx.homeDir)] : []),
  }),
  opaqueDescriptor({
    id: "profile-journal",
    title: "profile journal",
    scope: "profile",
    pathKind: "directory",
    matchMode: "prefix",
    schemaField: null,
    currentVersion: null,
    minReadableVersion: null,
    minWritableVersion: null,
    criticality: "supporting",
    classification: "append-only-log",
    readPolicy: "opaque",
    lockDomain: "profile",
    doctorAction: "repair",
    resolvePaths: (ctx) => (ctx.homeDir ? [profileJournalDir(ctx.homeDir)] : []),
  }),
  opaqueDescriptor({
    id: "profile-perf-reports",
    title: "profile perf reports",
    scope: "profile",
    pathKind: "directory",
    matchMode: "prefix",
    schemaField: null,
    currentVersion: null,
    minReadableVersion: null,
    minWritableVersion: null,
    criticality: "derived",
    classification: "derived-discardable",
    readPolicy: "opaque",
    lockDomain: "profile",
    doctorAction: "prune",
    resolvePaths: (ctx) => (ctx.homeDir ? [profilePerfReportsDir(ctx.homeDir)] : []),
  }),
  opaqueDescriptor({
    id: "profile-vdiff-browser-profile",
    title: "vdiff browser profile",
    scope: "profile",
    pathKind: "directory",
    matchMode: "prefix",
    schemaField: null,
    currentVersion: null,
    minReadableVersion: null,
    minWritableVersion: null,
    criticality: "supporting",
    classification: "durable",
    readPolicy: "opaque",
    lockDomain: "profile",
    doctorAction: "repair",
    resolvePaths: (ctx) => (ctx.homeDir ? [vdiffBrowserProfileDir(ctx.homeDir)] : []),
  }),
  customOpaqueDescriptor({
    id: "profile-root-lock",
    title: "profile root lock",
    scope: "profile",
    pathKind: "plain-file",
    lockDomain: "profile",
    classification: "ephemeral",
    doctorAction: "none",
    resolvePaths: (ctx) => (ctx.homeDir ? [path.join(profileDir(ctx.homeDir), ".lock")] : []),
    ownsPath: (candidatePath, ctx) => (ctx.homeDir ? ownsExactPath(candidatePath, path.join(profileDir(ctx.homeDir), ".lock")) : false),
  }),
  customOpaqueDescriptor({
    id: "profile-root-lock-manager",
    title: "profile root lock manager",
    scope: "profile",
    pathKind: "plain-file",
    lockDomain: "profile",
    classification: "ephemeral",
    doctorAction: "none",
    resolvePaths: (ctx) => (ctx.homeDir ? [path.join(profileDir(ctx.homeDir), ".lock.lock")] : []),
    ownsPath: (candidatePath, ctx) => (ctx.homeDir ? ownsExactPath(candidatePath, path.join(profileDir(ctx.homeDir), ".lock.lock")) : false),
  }),
  customOpaqueDescriptor({
    id: "profile-sidequests-registry-temp",
    title: "profile sidequests registry temp",
    scope: "profile",
    pathKind: "json-file",
    lockDomain: "profile",
    classification: "ephemeral",
    doctorAction: "prune",
    resolvePaths: (ctx) => (ctx.homeDir ? [path.join(path.dirname(profileSidequestsRegistryPath(ctx.homeDir)), "sidequests.json.tmp.0.0")] : []),
    ownsPath: (candidatePath, ctx) => (ctx.homeDir ? ownsAtomicTempFile(candidatePath, profileSidequestsRegistryPath(ctx.homeDir)) : false),
  }),
  versionedJsonDescriptor({
    id: "workspace-config",
    title: "workspace config",
    scope: "workspace",
    pathKind: "json-file",
    matchMode: "exact",
    schemaField: "version",
    currentVersion: CONFIG_VERSION,
    minReadableVersion: CONFIG_VERSION,
    minWritableVersion: CONFIG_VERSION,
    criticality: "important",
    classification: "durable",
    readPolicy: "current-only",
    lockDomain: "workspace",
    doctorAction: "manual",
    resolvePaths: (ctx) => (ctx.workspaceDir ? [workspaceConfigPath(ctx.workspaceDir)] : []),
  }),
  opaqueDescriptor({
    id: "workspace-meta",
    title: "repo metadata",
    scope: "workspace",
    pathKind: "json-file",
    matchMode: "exact",
    schemaField: null,
    currentVersion: null,
    minReadableVersion: null,
    minWritableVersion: null,
    criticality: "important",
    classification: "durable",
    readPolicy: "opaque",
    lockDomain: "workspace",
    doctorAction: "repair",
    resolvePaths: (ctx) => (ctx.workspaceDir ? [metaPath(ctx.workspaceDir)] : []),
  }),
  opaqueDescriptor({
    id: "workspace-repo-identity",
    title: "repo identity",
    scope: "workspace",
    pathKind: "plain-file",
    matchMode: "exact",
    schemaField: null,
    currentVersion: null,
    minReadableVersion: null,
    minWritableVersion: null,
    criticality: "critical",
    classification: "durable",
    readPolicy: "opaque",
    lockDomain: "workspace",
    doctorAction: "repair",
    resolvePaths: (ctx) => (ctx.workspaceDir ? [workspaceRepoIdPath(ctx.workspaceDir)] : []),
  }),
  opaqueDescriptor({
    id: "workspace-counter",
    title: "changelist counter",
    scope: "workspace",
    pathKind: "plain-file",
    matchMode: "exact",
    schemaField: null,
    currentVersion: null,
    minReadableVersion: null,
    minWritableVersion: null,
    criticality: "supporting",
    classification: "durable",
    readPolicy: "opaque",
    lockDomain: "workspace",
    doctorAction: "manual",
    resolvePaths: (ctx) => (ctx.workspaceDir ? [counterPath(ctx.workspaceDir)] : []),
  }),
  {
    id: "workspace-streams",
    title: "workspace streams store",
    scope: "workspace",
    pathKind: "json-file",
    matchMode: "exact",
    schemaField: "schemaVersion",
    currentVersion: STREAMS_SCHEMA_VERSION,
    minReadableVersion: STREAMS_SCHEMA_VERSION,
    minWritableVersion: STREAMS_SCHEMA_VERSION,
    criticality: "critical",
    classification: "durable",
    readPolicy: "doctor-fix",
    lockDomain: "workspace",
    doctorAction: "migrate",
    resolvePaths: (ctx) => (ctx.workspaceDir ? [streamsPath(ctx.workspaceDir)] : []),
    inspect: inspectStreamsStore,
    migrate: migrateStreamsStore,
  },
  versionedJsonDescriptor({
    id: "workspace-resolution-cache",
    title: "resolution cache",
    scope: "workspace",
    pathKind: "json-file",
    matchMode: "exact",
    schemaField: "version",
    currentVersion: RESOLUTION_CACHE_VERSION,
    minReadableVersion: RESOLUTION_CACHE_VERSION,
    minWritableVersion: RESOLUTION_CACHE_VERSION,
    criticality: "critical",
    classification: "durable",
    readPolicy: "doctor-fix",
    lockDomain: "workspace",
    doctorAction: "migrate",
    resolvePaths: (ctx) => (ctx.workspaceDir ? [resolutionCachePath(ctx.workspaceDir)] : []),
    migrate: migrateResolutionCache,
  }),
  opaqueDescriptor({
    id: "workspace-git-hooks",
    title: "managed git hooks",
    scope: "workspace",
    pathKind: "directory",
    matchMode: "prefix",
    schemaField: null,
    currentVersion: null,
    minReadableVersion: null,
    minWritableVersion: null,
    criticality: "important",
    classification: "durable",
    readPolicy: "opaque",
    lockDomain: "workspace",
    doctorAction: "repair",
    resolvePaths: (ctx) => (ctx.workspaceDir ? [gitInterlockHooksDir(ctx.workspaceDir)] : []),
  }),
  opaqueDescriptor({
    id: "workspace-git-exclude",
    title: "managed git exclude metadata",
    scope: "workspace",
    pathKind: "plain-file",
    matchMode: "exact",
    schemaField: null,
    currentVersion: null,
    minReadableVersion: null,
    minWritableVersion: null,
    criticality: "supporting",
    classification: "durable",
    readPolicy: "opaque",
    lockDomain: "git-metadata",
    doctorAction: "repair",
    resolvePaths: (ctx) => (ctx.repoRoot ? [workspaceGitInfoExcludePath(ctx.repoRoot)] : []),
  }),
  customOpaqueDescriptor({
    id: "workspace-root-lock",
    title: "workspace root lock",
    scope: "workspace",
    pathKind: "plain-file",
    lockDomain: "workspace",
    classification: "ephemeral",
    doctorAction: "none",
    resolvePaths: (ctx) => (ctx.workspaceDir ? [path.join(ctx.workspaceDir, ".lock")] : []),
    ownsPath: (candidatePath, ctx) => (ctx.workspaceDir ? ownsExactPath(candidatePath, path.join(ctx.workspaceDir, ".lock")) : false),
  }),
  customOpaqueDescriptor({
    id: "workspace-root-lock-manager",
    title: "workspace root lock manager",
    scope: "workspace",
    pathKind: "plain-file",
    lockDomain: "workspace",
    classification: "ephemeral",
    doctorAction: "none",
    resolvePaths: (ctx) => (ctx.workspaceDir ? [path.join(ctx.workspaceDir, ".lock.lock")] : []),
    ownsPath: (candidatePath, ctx) => (ctx.workspaceDir ? ownsExactPath(candidatePath, path.join(ctx.workspaceDir, ".lock.lock")) : false),
  }),
  customOpaqueDescriptor({
    id: "workspace-meta-temp",
    title: "workspace meta temp",
    scope: "workspace",
    pathKind: "json-file",
    lockDomain: "workspace",
    classification: "ephemeral",
    doctorAction: "prune",
    resolvePaths: (ctx) => (ctx.workspaceDir ? [path.join(path.dirname(metaPath(ctx.workspaceDir)), `${path.basename(metaPath(ctx.workspaceDir))}.tmp.0.0`)] : []),
    ownsPath: (candidatePath, ctx) => (ctx.workspaceDir ? ownsAtomicTempFile(candidatePath, metaPath(ctx.workspaceDir)) : false),
  }),
  customOpaqueDescriptor({
    id: "workspace-repo-identity-temp",
    title: "workspace repo identity temp",
    scope: "workspace",
    pathKind: "plain-file",
    lockDomain: "workspace",
    classification: "ephemeral",
    doctorAction: "prune",
    resolvePaths: (ctx) => (ctx.workspaceDir ? [path.join(path.dirname(workspaceRepoIdPath(ctx.workspaceDir)), `${path.basename(workspaceRepoIdPath(ctx.workspaceDir))}.tmp.0.0`)] : []),
    ownsPath: (candidatePath, ctx) => (ctx.workspaceDir ? ownsAtomicTempFile(candidatePath, workspaceRepoIdPath(ctx.workspaceDir)) : false),
  }),
  customOpaqueDescriptor({
    id: "workspace-streams-temp",
    title: "workspace streams temp",
    scope: "workspace",
    pathKind: "json-file",
    lockDomain: "workspace",
    classification: "ephemeral",
    doctorAction: "prune",
    resolvePaths: (ctx) => (ctx.workspaceDir ? [path.join(path.dirname(streamsPath(ctx.workspaceDir)), "streams.json.tmp.0.0")] : []),
    ownsPath: (candidatePath, ctx) => (ctx.workspaceDir ? ownsAtomicTempFile(candidatePath, streamsPath(ctx.workspaceDir)) : false),
  }),
  customOpaqueDescriptor({
    id: "workspace-shelves-lock",
    title: "workspace shelves lock",
    scope: "workspace",
    pathKind: "plain-file",
    lockDomain: "shelves",
    classification: "ephemeral",
    doctorAction: "none",
    resolvePaths: (ctx) => (ctx.workspaceDir ? [path.join(shelvesRoot(ctx.workspaceDir), ".lock")] : []),
    ownsPath: (candidatePath, ctx) => (ctx.workspaceDir ? ownsExactPath(candidatePath, path.join(shelvesRoot(ctx.workspaceDir), ".lock")) : false),
  }),
  customOpaqueDescriptor({
    id: "workspace-shelves-lock-manager",
    title: "workspace shelves lock manager",
    scope: "workspace",
    pathKind: "plain-file",
    lockDomain: "shelves",
    classification: "ephemeral",
    doctorAction: "none",
    resolvePaths: (ctx) => (ctx.workspaceDir ? [path.join(shelvesRoot(ctx.workspaceDir), ".lock.lock")] : []),
    ownsPath: (candidatePath, ctx) => (ctx.workspaceDir ? ownsExactPath(candidatePath, path.join(shelvesRoot(ctx.workspaceDir), ".lock.lock")) : false),
  }),
  customOpaqueDescriptor({
    id: "workspace-shelf-temp",
    title: "workspace shelf temp",
    scope: "workspace",
    pathKind: "archive",
    lockDomain: "shelves",
    classification: "ephemeral",
    doctorAction: "manual",
    resolvePaths: (ctx) => (ctx.workspaceDir ? [path.join(shelvesRoot(ctx.workspaceDir), "default.dpk.0.tmp")] : []),
    ownsPath: (candidatePath, ctx) => (ctx.workspaceDir ? ownsShelfTempArchive(candidatePath, shelvesRoot(ctx.workspaceDir)) : false),
  }),
  opaqueDescriptor({
    id: "workspace-shelves",
    title: "shelf archives",
    scope: "workspace",
    pathKind: "archive",
    matchMode: "prefix",
    schemaField: null,
    currentVersion: null,
    minReadableVersion: null,
    minWritableVersion: null,
    criticality: "important",
    classification: "durable",
    readPolicy: "opaque",
    lockDomain: "shelves",
    doctorAction: "manual",
    resolvePaths: (ctx) => (ctx.workspaceDir ? [shelvesRoot(ctx.workspaceDir)] : []),
  }),
  opaqueDescriptor({
    id: "workspace-journal",
    title: "repo journal",
    scope: "workspace",
    pathKind: "directory",
    matchMode: "prefix",
    schemaField: null,
    currentVersion: null,
    minReadableVersion: null,
    minWritableVersion: null,
    criticality: "supporting",
    classification: "append-only-log",
    readPolicy: "opaque",
    lockDomain: "workspace",
    doctorAction: "manual",
    resolvePaths: (ctx) => (ctx.workspaceDir ? [workspaceJournalDir(ctx.workspaceDir)] : []),
  }),
  opaqueDescriptor({
    id: "workspace-worktrees-root",
    title: "worktree state root",
    scope: "workspace",
    pathKind: "directory",
    matchMode: "prefix",
    schemaField: null,
    currentVersion: null,
    minReadableVersion: null,
    minWritableVersion: null,
    criticality: "supporting",
    classification: "durable",
    readPolicy: "opaque",
    lockDomain: "workspace",
    doctorAction: "none",
    resolvePaths: (ctx) => (ctx.workspaceDir ? [worktreesRoot(ctx.workspaceDir)] : []),
  }),
  opaqueDescriptor({
    id: "workspace-legacy-sidequests-marker",
    title: "retired per-repo sidequest registry",
    scope: "workspace",
    pathKind: "json-file",
    matchMode: "exact",
    schemaField: null,
    currentVersion: null,
    minReadableVersion: null,
    minWritableVersion: null,
    criticality: "derived",
    classification: "retired",
    readPolicy: "opaque",
    lockDomain: "workspace",
    doctorAction: "repair",
    resolvePaths: (ctx) => (ctx.workspaceDir ? [path.join(ctx.workspaceDir, "sidequests.json")] : []),
  }),
  versionedJsonDescriptor({
    id: "workspace-dev-perf-toggle",
    title: "perf toggle marker",
    scope: "workspace",
    pathKind: "json-file",
    matchMode: "exact",
    schemaField: "version",
    currentVersion: PERF_TOGGLE_VERSION,
    minReadableVersion: PERF_TOGGLE_VERSION,
    minWritableVersion: PERF_TOGGLE_VERSION,
    criticality: "derived",
    classification: "derived-discardable",
    readPolicy: "best-effort",
    lockDomain: "workspace",
    doctorAction: "rebuild",
    resolvePaths: (ctx) => (ctx.workspaceDir ? [perfTogglePath(ctx.workspaceDir)] : []),
  }),
  opaqueDescriptor({
    id: "workspace-perf-reports",
    title: "perf reports",
    scope: "workspace",
    pathKind: "directory",
    matchMode: "prefix",
    schemaField: null,
    currentVersion: null,
    minReadableVersion: null,
    minWritableVersion: null,
    criticality: "derived",
    classification: "derived-discardable",
    readPolicy: "opaque",
    lockDomain: "workspace",
    doctorAction: "prune",
    resolvePaths: (ctx) => (ctx.workspaceDir ? [workspacePerfReportsDir(ctx.workspaceDir)] : []),
  }),
  opaqueDescriptor({
    id: "workspace-vdiff-server-state",
    title: "vdiff server state",
    scope: "workspace",
    pathKind: "directory",
    matchMode: "prefix",
    schemaField: null,
    currentVersion: null,
    minReadableVersion: null,
    minWritableVersion: null,
    criticality: "derived",
    classification: "derived-discardable",
    readPolicy: "opaque",
    lockDomain: "workspace",
    doctorAction: "prune",
    resolvePaths: (ctx) => (ctx.workspaceDir ? [workspaceVdiffDir(ctx.workspaceDir)] : []),
  }),
  {
    id: "workspace-vdiff-diagnostics",
    title: "vdiff diagnostics",
    scope: "workspace",
    pathKind: "json-file",
    matchMode: "custom",
    schemaField: null,
    currentVersion: null,
    minReadableVersion: null,
    minWritableVersion: null,
    criticality: "derived",
    classification: "derived-discardable",
    readPolicy: "opaque",
    lockDomain: "workspace",
    doctorAction: "prune",
    resolvePaths: (ctx) => (ctx.repoRoot ? [ctx.repoRoot] : []),
    inspect(ctx) {
      const root = ctx.repoRoot;
      return {
        storeId: "workspace-vdiff-diagnostics",
        status: root ? "unversioned" : "absent",
        path: root ?? null,
        detectedVersion: null,
        currentVersion: null,
        schemaField: null,
        detail: root
          ? "vdiff diagnostics are per-session .sd-vdiff-*.json/.log files under the repo root."
          : "vdiff diagnostics are not addressable in this context.",
      };
    },
    ownsPath(candidatePath, ctx) {
      if (!ctx.repoRoot) {
        return false;
      }
      const parent = path.resolve(path.dirname(candidatePath));
      const root = path.resolve(ctx.repoRoot);
      if ((process.platform === "win32" ? parent.toLowerCase() !== root.toLowerCase() : parent !== root)) {
        return false;
      }
      return /^\.sd-vdiff-.*\.(json|log)$/.test(path.basename(candidatePath));
    },
  },
  opaqueDescriptor({
    id: "workspace-review-sessions",
    title: "unified review sessions",
    scope: "workspace",
    pathKind: "directory",
    matchMode: "prefix",
    schemaField: null,
    currentVersion: null,
    minReadableVersion: null,
    minWritableVersion: null,
    criticality: "derived",
    classification: "derived-discardable",
    readPolicy: "opaque",
    lockDomain: "workspace",
    // Doctor reclaims dead/malformed sessions via the review-sessions check.
    // Live review runtimes must not be bulk-pruned; dead sessions are doctor reclaim.
    doctorAction: "manual",
    resolvePaths: (ctx) => (ctx.workspaceDir ? [reviewSessionsRoot(ctx.workspaceDir)] : []),
  }),
  versionedJsonDescriptor({
    id: "journal-undo-history",
    title: "undo history",
    scope: "workspace",
    pathKind: "json-file",
    matchMode: "exact",
    schemaField: "version",
    currentVersion: UNDO_HISTORY_VERSION,
    minReadableVersion: UNDO_HISTORY_VERSION,
    minWritableVersion: UNDO_HISTORY_VERSION,
    criticality: "important",
    classification: "durable",
    readPolicy: "current-only",
    lockDomain: "workspace",
    doctorAction: "manual",
    resolvePaths: (ctx) => (ctx.workspaceDir ? [workspaceUndoHistoryPath(ctx.workspaceDir)] : []),
  }),
  customOpaqueDescriptor({
    id: "journal-undo-history-temp",
    title: "undo history temp",
    scope: "workspace",
    pathKind: "json-file",
    lockDomain: "workspace",
    classification: "ephemeral",
    doctorAction: "prune",
    resolvePaths: (ctx) => (
      ctx.workspaceDir ? [`${workspaceUndoHistoryPath(ctx.workspaceDir)}.tmp.0.0`] : []
    ),
    ownsPath: (candidatePath, ctx) => (
      ctx.workspaceDir ? ownsAtomicTempFile(candidatePath, workspaceUndoHistoryPath(ctx.workspaceDir)) : false
    ),
  }),
  opaqueDescriptor({
    id: "journal-undo-snapshots",
    title: "undo snapshots",
    scope: "workspace",
    pathKind: "directory",
    matchMode: "prefix",
    schemaField: null,
    currentVersion: null,
    minReadableVersion: null,
    minWritableVersion: null,
    criticality: "important",
    classification: "durable",
    readPolicy: "opaque",
    lockDomain: "workspace",
    doctorAction: "manual",
    resolvePaths: (ctx) => (ctx.workspaceDir ? [workspaceUndoSnapshotsRoot(ctx.workspaceDir)] : []),
  }),
  versionedJsonDescriptor({
    id: "worktree-pending",
    title: "pending changelists",
    scope: "worktree",
    pathKind: "json-file",
    matchMode: "exact",
    schemaField: "version",
    currentVersion: PENDING_VERSION,
    minReadableVersion: PENDING_VERSION,
    minWritableVersion: PENDING_VERSION,
    criticality: "critical",
    classification: "durable",
    readPolicy: "doctor-fix",
    lockDomain: "worktree",
    doctorAction: "migrate",
    resolvePaths: (ctx) => (ctx.workspaceDir && ctx.wtName ? [pendingPath(ctx.workspaceDir, ctx.wtName)] : []),
    migrate: migratePending,
  }),
  versionedJsonDescriptor({
    id: "worktree-submit-receipt",
    title: "worktree submitted receipt",
    scope: "worktree",
    pathKind: "json-file",
    matchMode: "exact",
    schemaField: "version",
    currentVersion: 1,
    minReadableVersion: 1,
    minWritableVersion: 1,
    criticality: "critical",
    classification: "durable",
    readPolicy: "doctor-fix",
    lockDomain: "worktree",
    doctorAction: "migrate",
    resolvePaths: (ctx) => (ctx.workspaceDir && ctx.wtName
      ? [path.join(worktreeDir(ctx.workspaceDir, ctx.wtName), "submit-receipt.json")] : []),
  }),
  versionedJsonDescriptor({
    id: "worktree-state-cache",
    title: "worktree state cache",
    scope: "worktree",
    pathKind: "json-file",
    matchMode: "exact",
    schemaField: "version",
    currentVersion: STATE_VERSION,
    minReadableVersion: STATE_VERSION,
    minWritableVersion: STATE_VERSION,
    criticality: "derived",
    classification: "derived-discardable",
    readPolicy: "best-effort",
    lockDomain: "worktree",
    doctorAction: "rebuild",
    resolvePaths: (ctx) => (ctx.workspaceDir && ctx.wtName ? [statePath(ctx.workspaceDir, ctx.wtName)] : []),
  }),
  versionedJsonDescriptor({
    id: "worktree-conflicts",
    title: "worktree conflicts store",
    scope: "worktree",
    pathKind: "json-file",
    matchMode: "exact",
    schemaField: "version",
    currentVersion: CONFLICTS_VERSION,
    minReadableVersion: CONFLICTS_VERSION,
    minWritableVersion: CONFLICTS_VERSION,
    criticality: "critical",
    classification: "durable",
    readPolicy: "doctor-fix",
    lockDomain: "workspace",
    doctorAction: "migrate",
    resolvePaths: (ctx) => (ctx.workspaceDir && ctx.wtName ? [conflictsPath(ctx.workspaceDir, ctx.wtName)] : []),
    migrate: migrateConflicts,
  }),
  versionedJsonDescriptor({
    id: "worktree-merge-transaction",
    title: "merge transaction",
    scope: "worktree",
    pathKind: "json-file",
    matchMode: "exact",
    schemaField: "version",
    currentVersion: MERGE_TRANSACTION_VERSION,
    minReadableVersion: MERGE_TRANSACTION_VERSION,
    minWritableVersion: MERGE_TRANSACTION_VERSION,
    criticality: "critical",
    classification: "durable",
    readPolicy: "current-only",
    lockDomain: "workspace",
    doctorAction: "manual",
    resolvePaths: (ctx) => (ctx.workspaceDir && ctx.wtName ? [mergeTransactionPath(ctx.workspaceDir, ctx.wtName)] : []),
  }),
  versionedJsonDescriptor({
    id: "worktree-carry-journal",
    title: "carry journal",
    scope: "worktree",
    pathKind: "json-file",
    matchMode: "exact",
    schemaField: "version",
    currentVersion: CARRY_JOURNAL_VERSION,
    minReadableVersion: CARRY_JOURNAL_VERSION,
    minWritableVersion: CARRY_JOURNAL_VERSION,
    criticality: "critical",
    classification: "durable",
    readPolicy: "current-only",
    lockDomain: "carry-guard",
    doctorAction: "migrate",
    resolvePaths: (ctx) => (ctx.workspaceDir && ctx.wtName ? [carryJournalPath(ctx.workspaceDir, ctx.wtName)] : []),
    migrate: migrateCarry,
  }),
  opaqueDescriptor({
    id: "workspace-unsubmit-guard",
    title: "unsubmit repository guard directory",
    scope: "workspace",
    pathKind: "directory",
    matchMode: "prefix",
    schemaField: null,
    currentVersion: null,
    minReadableVersion: null,
    minWritableVersion: null,
    criticality: "supporting",
    classification: "ephemeral",
    readPolicy: "opaque",
    lockDomain: "workspace",
    doctorAction: "none",
    resolvePaths: (ctx) => (ctx.workspaceDir ? [unsubmitGuardDir(ctx.workspaceDir)] : []),
  }),
  opaqueDescriptor({
    id: "worktree-carry-guard",
    title: "carry guard directory",
    scope: "worktree",
    pathKind: "directory",
    matchMode: "prefix",
    schemaField: null,
    currentVersion: null,
    minReadableVersion: null,
    minWritableVersion: null,
    criticality: "supporting",
    classification: "ephemeral",
    readPolicy: "opaque",
    lockDomain: "carry-guard",
    doctorAction: "none",
    resolvePaths: (ctx) => (ctx.workspaceDir && ctx.wtName ? [carryGuardDir(ctx.workspaceDir, ctx.wtName)] : []),
  }),
  opaqueDescriptor({
    id: "worktree-submit-atomic",
    title: "submit atomic guard",
    scope: "worktree",
    pathKind: "directory",
    matchMode: "prefix",
    schemaField: null,
    currentVersion: null,
    minReadableVersion: null,
    minWritableVersion: null,
    criticality: "supporting",
    classification: "ephemeral",
    readPolicy: "opaque",
    lockDomain: "worktree",
    doctorAction: "none",
    resolvePaths: (ctx) => (ctx.workspaceDir && ctx.wtName ? [submitAtomicDir(ctx.workspaceDir, ctx.wtName)] : []),
  }),
  customOpaqueDescriptor({
    id: "worktree-lock",
    title: "worktree lock",
    scope: "worktree",
    pathKind: "plain-file",
    lockDomain: "worktree",
    classification: "ephemeral",
    doctorAction: "none",
    resolvePaths: (ctx) => (ctx.workspaceDir && ctx.wtName ? [path.join(ctx.workspaceDir, "worktrees", ctx.wtName, ".lock")] : []),
    ownsPath: (candidatePath, ctx) => (ctx.workspaceDir && ctx.wtName ? ownsExactPath(candidatePath, path.join(ctx.workspaceDir, "worktrees", ctx.wtName, ".lock")) : false),
  }),
  customOpaqueDescriptor({
    id: "worktree-lock-manager",
    title: "worktree lock manager",
    scope: "worktree",
    pathKind: "plain-file",
    lockDomain: "worktree",
    classification: "ephemeral",
    doctorAction: "none",
    resolvePaths: (ctx) => (ctx.workspaceDir && ctx.wtName ? [path.join(ctx.workspaceDir, "worktrees", ctx.wtName, ".lock.lock")] : []),
    ownsPath: (candidatePath, ctx) => (ctx.workspaceDir && ctx.wtName ? ownsExactPath(candidatePath, path.join(ctx.workspaceDir, "worktrees", ctx.wtName, ".lock.lock")) : false),
  }),
  customOpaqueDescriptor({
    id: "worktree-scratch-index-lock",
    title: "worktree scratch index lock",
    scope: "worktree",
    pathKind: "plain-file",
    lockDomain: "worktree",
    classification: "ephemeral",
    doctorAction: "none",
    resolvePaths: (ctx) => (ctx.workspaceDir && ctx.wtName ? [path.join(ctx.workspaceDir, "worktrees", ctx.wtName, "scratch.idx.lock")] : []),
    ownsPath: (candidatePath, ctx) => (ctx.workspaceDir && ctx.wtName ? ownsExactPath(candidatePath, path.join(ctx.workspaceDir, "worktrees", ctx.wtName, "scratch.idx.lock")) : false),
  }),
  customOpaqueDescriptor({
    id: "worktree-pending-temp",
    title: "worktree pending temp",
    scope: "worktree",
    pathKind: "json-file",
    lockDomain: "worktree",
    classification: "ephemeral",
    doctorAction: "prune",
    resolvePaths: (ctx) => (ctx.workspaceDir && ctx.wtName ? [path.join(ctx.workspaceDir, "worktrees", ctx.wtName, "pending.json.tmp.0.0")] : []),
    ownsPath: (candidatePath, ctx) => (ctx.workspaceDir && ctx.wtName ? ownsAtomicTempFile(candidatePath, pendingPath(ctx.workspaceDir, ctx.wtName)) : false),
  }),
  customOpaqueDescriptor({
    id: "worktree-scratch-index-temp",
    title: "worktree scratch index temp",
    scope: "worktree",
    pathKind: "plain-file",
    lockDomain: "worktree",
    classification: "ephemeral",
    doctorAction: "prune",
    resolvePaths: (ctx) => (ctx.workspaceDir && ctx.wtName ? [path.join(path.dirname(scratchIndexPath(ctx.workspaceDir, ctx.wtName)), `${path.basename(scratchIndexPath(ctx.workspaceDir, ctx.wtName))}.tmp.0.0`)] : []),
    ownsPath: (candidatePath, ctx) => (ctx.workspaceDir && ctx.wtName ? ownsAtomicTempFile(candidatePath, scratchIndexPath(ctx.workspaceDir, ctx.wtName)) : false),
  }),
  opaqueDescriptor({
    id: "worktree-scratch-index",
    title: "scratch index",
    scope: "worktree",
    pathKind: "plain-file",
    matchMode: "exact",
    schemaField: null,
    currentVersion: null,
    minReadableVersion: null,
    minWritableVersion: null,
    criticality: "derived",
    classification: "ephemeral",
    readPolicy: "opaque",
    lockDomain: "worktree",
    doctorAction: "none",
    resolvePaths: (ctx) => (ctx.workspaceDir && ctx.wtName ? [scratchIndexPath(ctx.workspaceDir, ctx.wtName)] : []),
  }),
  {
    id: "external-state-archive",
    title: "state export archive",
    scope: "external",
    pathKind: "external-artifact",
    matchMode: "custom",
    schemaField: null,
    currentVersion: null,
    minReadableVersion: null,
    minWritableVersion: null,
    criticality: "supporting",
    classification: "durable",
    readPolicy: "opaque",
    lockDomain: "none",
    doctorAction: "manual",
    resolvePaths: () => [],
    inspect() {
      return externalArtifactInspection("external-state-archive", "state export archives are external artifacts chosen per command invocation.");
    },
    ownsPath: () => false,
  },
  {
    id: "external-journal-archive",
    title: "journal export archive",
    scope: "external",
    pathKind: "external-artifact",
    matchMode: "custom",
    schemaField: null,
    currentVersion: null,
    minReadableVersion: null,
    minWritableVersion: null,
    criticality: "supporting",
    classification: "durable",
    readPolicy: "opaque",
    lockDomain: "none",
    doctorAction: "manual",
    resolvePaths: () => [],
    inspect() {
      return externalArtifactInspection("external-journal-archive", "journal export archives are external artifacts chosen per command invocation.");
    },
    ownsPath: () => false,
  },
  {
    id: "external-pack-archive",
    title: "pack archive",
    scope: "external",
    pathKind: "external-artifact",
    matchMode: "custom",
    schemaField: null,
    currentVersion: null,
    minReadableVersion: null,
    minWritableVersion: null,
    criticality: "important",
    classification: "durable",
    readPolicy: "opaque",
    lockDomain: "none",
    doctorAction: "manual",
    resolvePaths: () => [],
    inspect() {
      return externalArtifactInspection("external-pack-archive", "pack archives are external artifacts chosen per command invocation.");
    },
    ownsPath: () => false,
  },
  {
    id: "external-vdiff-html",
    title: "vdiff HTML artifact",
    scope: "external",
    pathKind: "external-artifact",
    matchMode: "custom",
    schemaField: null,
    currentVersion: null,
    minReadableVersion: null,
    minWritableVersion: null,
    criticality: "derived",
    classification: "derived-discardable",
    readPolicy: "opaque",
    lockDomain: "none",
    doctorAction: "none",
    resolvePaths: () => [],
    inspect() {
      return externalArtifactInspection("external-vdiff-html", "vdiff HTML output is a user-selected external artifact.");
    },
    ownsPath: () => false,
  },
];

const descriptorsById = new Map(persistentStoreDescriptors.map((descriptor) => [descriptor.id, descriptor] as const));

export function listPersistentStoreDescriptors(): readonly PersistentStoreDescriptor[] {
  return persistentStoreDescriptors;
}

export function persistentStoreDescriptor(id: string): PersistentStoreDescriptor {
  const descriptor = descriptorsById.get(id);
  if (!descriptor) {
    throw new Error(`unknown persistent store descriptor: ${id}`);
  }
  return descriptor;
}

export function findPersistentStoreDescriptorForPath(
  candidatePath: string,
  ctx: PersistentStoreContext,
): PersistentStoreDescriptor | null {
  return findPersistentStoreForPath(persistentStoreDescriptors, candidatePath, ctx);
}

export function assertPersistentWriteTargetRegistered(
  candidatePath: string,
  ctx: PersistentStoreContext,
): PersistentStoreDescriptor {
  return assertRegisteredPersistentWriteTarget(persistentStoreDescriptors, candidatePath, ctx);
}

export function inspectPersistentStore(id: string, ctx: PersistentStoreContext): PersistentStoreInspection {
  return persistentStoreDescriptor(id).inspect(ctx);
}

export function assertCurrentPersistentStoreById(id: string, ctx: PersistentStoreContext): PersistentStoreInspection {
  return assertCurrentPersistentStore(persistentStoreDescriptor(id), ctx);
}

export function migratePersistentStore(id: string, ctx: PersistentStoreContext): PersistentStoreMigrationResult | null {
  const descriptor = persistentStoreDescriptor(id);
  return descriptor.migrate ? descriptor.migrate(ctx) : null;
}

export function inspectSchemaTrackedStores(
  ctx: PersistentStoreContext,
  options: { skipIds?: Iterable<string> } = {},
): Array<{ descriptor: PersistentStoreDescriptor; inspection: PersistentStoreInspection }> {
  const skipIds = new Set(options.skipIds ?? []);
  return persistentStoreDescriptors
    .filter((descriptor) => !skipIds.has(descriptor.id))
    .filter((descriptor) => descriptor.currentVersion !== null)
    .filter((descriptor) => descriptor.resolvePaths(ctx).length > 0)
    .map((descriptor) => ({ descriptor, inspection: descriptor.inspect(ctx) }));
}
