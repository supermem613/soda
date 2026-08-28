import path from "node:path";
import crypto from "node:crypto";
import type { JsonObject } from "../domain/json.js";
import { isObjectOrNull, isRuntimeNumber, isRuntimeString } from "../domain/runtime-type.js";

import { fs } from "../platform/hostFs.js";
import { ensureDir, gitInterlockMetaPath } from "../workspace/paths.js";

export interface GitInterlockProvenanceRecord {
  priorHooksPath: string;
  resolvedHooksPath: string;
  scope: string;
  generation: number;
  capturedAt: string;
  restorationToken: string;
}

export interface GitInterlockProvenanceArgs {
  repoRoot: string;
  workspaceDir: string;
  priorHooksPath: string;
  scope: string;
  generation: number;
  capturedAt: string;
  restorationToken: string;
  currentConfig: string;
}

export interface GitInterlockProvenanceBuildArgs {
  repoRoot: string;
  priorHooksPath: string;
  scope: string;
  generation: number;
  capturedAt: string;
  currentConfig: string;
  restorationToken?: string;
}

export interface GitInterlockProvenanceReadArgs {
  repoRoot: string;
  workspaceDir: string;
}

export interface GitInterlockProvenanceSwapArgs {
  repoRoot: string;
  workspaceDir: string;
  currentConfig: string;
  replacement: GitInterlockProvenanceRecord;
}

interface DurableGitInterlockMeta {
  version: 1;
  priorHooksPath: string;
  resolvedHooksPath: string;
  scope: string;
  generation: number;
  capturedAt: string;
  restorationToken: string;
  currentConfig: string;
}

function toDurableMeta(record: GitInterlockProvenanceRecord, currentConfig: string): DurableGitInterlockMeta {
  return {
    version: 1,
    priorHooksPath: record.priorHooksPath,
    resolvedHooksPath: record.resolvedHooksPath,
    scope: record.scope,
    generation: record.generation,
    capturedAt: record.capturedAt,
    restorationToken: record.restorationToken,
    currentConfig,
  };
}

function fromDurableMeta(meta: DurableGitInterlockMeta): GitInterlockProvenanceRecord {
  return {
    priorHooksPath: meta.priorHooksPath,
    resolvedHooksPath: meta.resolvedHooksPath,
    scope: meta.scope,
    generation: meta.generation,
    capturedAt: meta.capturedAt,
    restorationToken: meta.restorationToken,
  };
}

function isRecord<TUnparsed>(value: TUnparsed): value is TUnparsed & JsonObject {
  return isObjectOrNull(value) && value !== null && !Array.isArray(value);
}

function assertValidDurableMeta<TUnparsed>(meta: TUnparsed, pathHint: string): DurableGitInterlockMeta {
  if (!isRecord(meta)) {
    throw new Error(`malformed git interlock metadata at ${pathHint}: payload is not an object`);
  }
  const value = meta;
  if (value.version !== 1) {
    throw new Error(`malformed git interlock metadata at ${pathHint}: unsupported version ${String(value.version)}`);
  }

  const priorHooksPath = value.priorHooksPath;
  if (!isRuntimeString(priorHooksPath)) {
    throw new Error(`malformed git interlock metadata at ${pathHint}: priorHooksPath is invalid`);
  }

  const resolvedHooksPath = value.resolvedHooksPath;
  if (!isRuntimeString(resolvedHooksPath)) {
    throw new Error(`malformed git interlock metadata at ${pathHint}: resolvedHooksPath is invalid`);
  }

  const scope = value.scope;
  if (!isRuntimeString(scope)) {
    throw new Error(`malformed git interlock metadata at ${pathHint}: scope is invalid`);
  }

  const generation = value.generation;
  if (!isRuntimeNumber(generation) || !Number.isInteger(generation)) {
    throw new Error(`malformed git interlock metadata at ${pathHint}: generation is invalid`);
  }

  const capturedAt = value.capturedAt;
  if (!isRuntimeString(capturedAt)) {
    throw new Error(`malformed git interlock metadata at ${pathHint}: capturedAt is invalid`);
  }

  const restorationToken = value.restorationToken;
  if (!isRuntimeString(restorationToken)) {
    throw new Error(`malformed git interlock metadata at ${pathHint}: restorationToken is invalid`);
  }

  const currentConfig = value.currentConfig;
  if (!isRuntimeString(currentConfig)) {
    throw new Error(`malformed git interlock metadata at ${pathHint}: currentConfig is invalid`);
  }

  return {
    version: 1,
    priorHooksPath,
    resolvedHooksPath,
    scope,
    generation,
    capturedAt,
    restorationToken,
    currentConfig,
  };
}

function readInterlockMetaFile(workspaceDir: string): DurableGitInterlockMeta | null {
  const metaPath = gitInterlockMetaPath(workspaceDir);
  if (!fs.existsSync(metaPath)) {
    return null;
  }
  let text: string;
  try {
    text = fs.readFileSync(metaPath, "utf8");
  } catch (err) {
    throw new Error(`could not read git interlock metadata at ${metaPath}: ${(/* SAFETY: asserted as Error. */ err as Error).message}`);
  }
  let parsed: unknown;
  try {
    parsed = JSON.parse(text);
  } catch (err) {
    throw new Error(`malformed git interlock metadata at ${metaPath}: ${(/* SAFETY: asserted as Error. */ err as Error).message}`);
  }
  return assertValidDurableMeta(parsed, metaPath);
}

export function writeInterlockMeta(workspaceDir: string, record: GitInterlockProvenanceRecord, currentConfig: string): void {
  const metaPath = gitInterlockMetaPath(workspaceDir);
  ensureDir(path.dirname(metaPath));
  const payload = toDurableMeta(record, currentConfig);
  const text = `${JSON.stringify(payload, null, 2)}\n`;
  fs.writeFileSync(metaPath, text, "utf8");
}

export function readInterlockMeta(workspaceDir: string): GitInterlockProvenanceRecord | null {
  const meta = readInterlockMetaFile(workspaceDir);
  if (!meta) {
    return null;
  }
  return fromDurableMeta(meta);
}

export function computeRestorationToken(record: GitInterlockProvenanceRecord, currentConfig?: string): string {
  const payload = [
    record.priorHooksPath,
    record.resolvedHooksPath,
    record.scope,
    String(record.generation),
    record.capturedAt,
    currentConfig ?? "",
  ].join("\u0000");
  return crypto.createHash("sha256").update(payload, "utf8").digest("hex");
}

export function buildGitInterlockProvenanceRecord(args: GitInterlockProvenanceBuildArgs): GitInterlockProvenanceRecord {
  const resolvedHooksPath = path.resolve(args.repoRoot, args.priorHooksPath);
  const record: GitInterlockProvenanceRecord = {
    priorHooksPath: args.priorHooksPath,
    resolvedHooksPath,
    scope: args.scope,
    generation: args.generation,
    capturedAt: args.capturedAt,
    restorationToken: args.restorationToken ?? "",
  };
  return {
    ...record,
    restorationToken: record.restorationToken || computeRestorationToken(record, args.currentConfig),
  };
}

export function matchesRecordedGeneration(record: GitInterlockProvenanceRecord | DurableGitInterlockMeta, currentConfig: string): boolean {
  if ("currentConfig" in record) {
    return record.currentConfig === currentConfig;
  }
  return computeRestorationToken(record, currentConfig) === record.restorationToken;
}

export function recordGitInterlockProvenance(args: GitInterlockProvenanceArgs): GitInterlockProvenanceRecord {
  const record = buildGitInterlockProvenanceRecord({
    repoRoot: args.repoRoot,
    priorHooksPath: args.priorHooksPath,
    scope: args.scope,
    generation: args.generation,
    capturedAt: args.capturedAt,
    currentConfig: args.currentConfig,
    restorationToken: args.restorationToken,
  });
  writeInterlockMeta(args.workspaceDir, record, args.currentConfig);
  return record;
}

export function readGitInterlockProvenance(args: GitInterlockProvenanceReadArgs): GitInterlockProvenanceRecord | null {
  return readInterlockMeta(args.workspaceDir);
}

export function compareAndSwapGitInterlockProvenance(args: GitInterlockProvenanceSwapArgs): boolean {
  const meta = readInterlockMetaFile(args.workspaceDir);
  if (!meta) {
    return false;
  }
  if (!matchesRecordedGeneration(meta, args.currentConfig)) {
    return false;
  }
  writeInterlockMeta(args.workspaceDir, args.replacement, args.currentConfig);
  return true;
}
