/**
 * Unified durable review-session artifact for vdiff, tdiff, and sd review.
 *
 * Layout (under the soda workspace `.sd`):
 *   review/sessions/<id>/{manifest.json,journal.ndjson,runtime/,logs/}
 *
 * WHY: agent control plane and UI launchers must share one session identity,
 * lifecycle cleanup, and doctor reclaim surface. Diagnostic loose files under
 * the repo root are not the live registry.
 *
 * INVARIANT: only one current schemaVersion is readable. Unknown versions fail
 * loudly (principle 9). Dispose deletes the directory when openTaskCount is 0;
 * open tasks keep the journal and mark status suspended after runtime clears.
 */

import path from "node:path";

import { atomicWriteFileSync } from "../platform/atomicWrite.js";
import { fs } from "../platform/hostFs.js";
import {
  reviewSessionDir as workspaceReviewSessionDir,
  reviewSessionsRoot as workspaceReviewSessionsRoot,
} from "../workspace/paths.js";
import type { ReviewSessionStructure } from "./sessionStructure.js";

export const REVIEW_SESSION_SCHEMA_VERSION = 1 as const;

export type ReviewSessionSurface = "vdiff" | "tdiff";
export type ReviewSessionStatus = "running" | "suspended" | "closed";
export type ReviewRuntimeKind = "vdiff-worker" | "tdiff-process";

export interface ReviewSessionManifest {
  schemaVersion: typeof REVIEW_SESSION_SCHEMA_VERSION;
  sessionId: string;
  surface: ReviewSessionSurface;
  status: ReviewSessionStatus;
  createdAt: string;
  updatedAt: string;
  repoRoot: string;
  cwd: string;
  openTaskCount: number;
  rev: number;
  title?: string;
}

export interface ReviewSessionRuntime {
  schemaVersion: typeof REVIEW_SESSION_SCHEMA_VERSION;
  kind: ReviewRuntimeKind;
  pid: number;
  startedAt: string;
  heartbeatAt: string;
  url?: string;
  /** Advertised worker features. Example: ["navigate"]. */
  capabilities?: string[];
}

export interface ReviewSessionSnapshot {
  dir: string;
  manifest: ReviewSessionManifest;
  runtime: ReviewSessionRuntime | null;
  alive: boolean;
  sessionId: string;
}

export interface CreateReviewSessionInput {
  workspaceDir: string;
  repoRoot: string;
  sessionId: string;
  surface: ReviewSessionSurface;
  cwd: string;
  openTaskCount?: number;
  title?: string;
  now?: () => Date;
}

export interface UpdateReviewSessionRuntimeInput {
  workspaceDir: string;
  sessionId: string;
  runtime: Omit<ReviewSessionRuntime, "schemaVersion">;
  now?: () => Date;
}

export interface ListReviewSessionsInput {
  workspaceDir: string;
  isProcessAlive?: (pid: number) => boolean;
}

export interface DisposeReviewSessionInput {
  workspaceDir: string;
  sessionId: string;
  now?: () => Date;
}

export type DisposeReviewSessionOutcome =
  | { outcome: "deleted"; sessionId: string }
  | { outcome: "suspended"; sessionId: string; openTaskCount: number }
  | { outcome: "missing"; sessionId: string };

export function reviewSessionsRoot(workspaceDir: string): string {
  return workspaceReviewSessionsRoot(workspaceDir);
}

export function reviewSessionDir(workspaceDir: string, sessionId: string): string {
  return workspaceReviewSessionDir(workspaceDir, sanitizeSessionId(sessionId));
}

export function createReviewSession(input: CreateReviewSessionInput): { sessionId: string; dir: string } {
  const sessionId = sanitizeSessionId(input.sessionId);
  if (!sessionId) {
    throw new Error("review session id is required");
  }
  const now = (input.now ?? (() => new Date()))().toISOString();
  const dir = reviewSessionDir(input.workspaceDir, sessionId);
  fs.mkdirSync(path.join(dir, "runtime"), { recursive: true });
  fs.mkdirSync(path.join(dir, "logs"), { recursive: true });

  const manifest: ReviewSessionManifest = {
    schemaVersion: REVIEW_SESSION_SCHEMA_VERSION,
    sessionId,
    surface: input.surface,
    status: "running",
    createdAt: now,
    updatedAt: now,
    repoRoot: input.repoRoot,
    cwd: input.cwd,
    openTaskCount: input.openTaskCount ?? 0,
    rev: 0,
    ...(input.title !== undefined ? { title: input.title } : {}),
  };

  writeManifest(dir, manifest);
  const journalPath = path.join(dir, "journal.ndjson");
  if (!fs.existsSync(journalPath)) {
    atomicWriteFileSync(journalPath, "");
  }
  return { sessionId, dir };
}

export function updateReviewSessionRuntime(input: UpdateReviewSessionRuntimeInput): void {
  const dir = requireSessionDir(input.workspaceDir, input.sessionId);
  const manifest = readManifestFile(path.join(dir, "manifest.json"));
  const now = (input.now ?? (() => new Date()))().toISOString();
  const capabilities = input.runtime.capabilities?.filter(
    (value) => typeof value === "string" && value.length > 0,
  );
  const runtime: ReviewSessionRuntime = {
    schemaVersion: REVIEW_SESSION_SCHEMA_VERSION,
    kind: input.runtime.kind,
    pid: input.runtime.pid,
    startedAt: input.runtime.startedAt,
    heartbeatAt: input.runtime.heartbeatAt,
    ...(input.runtime.url !== undefined ? { url: input.runtime.url } : {}),
    ...(capabilities && capabilities.length > 0 ? { capabilities } : {}),
  };
  atomicWriteFileSync(runtimePath(dir), `${JSON.stringify(runtime)}\n`);
  writeManifest(dir, {
    ...manifest,
    status: "running",
    updatedAt: now,
    rev: manifest.rev + 1,
  });
}

export function clearReviewSessionRuntime(workspaceDir: string, sessionId: string): void {
  const dir = reviewSessionDir(workspaceDir, sessionId);
  const target = runtimePath(dir);
  if (fs.existsSync(target)) {
    fs.rmSync(target, { force: true });
  }
}

export function writeReviewSessionStructure(
  workspaceDir: string,
  sessionId: string,
  structure: ReviewSessionStructure,
): void {
  const dir = requireSessionDir(workspaceDir, sessionId);
  if (structure.schemaVersion !== REVIEW_SESSION_SCHEMA_VERSION) {
    throw new Error(
      `unsupported review structure schemaVersion: ${String(structure.schemaVersion)} (expected ${REVIEW_SESSION_SCHEMA_VERSION})`,
    );
  }
  atomicWriteFileSync(structurePath(dir), `${JSON.stringify(structure)}\n`);
}

export function readReviewSessionStructure(
  workspaceDir: string,
  sessionId: string,
): ReviewSessionStructure | null {
  const dir = reviewSessionDir(workspaceDir, sessionId);
  const filePath = structurePath(dir);
  if (!fs.existsSync(filePath)) {
    return null;
  }
  const raw = JSON.parse(fs.readFileSync(filePath, "utf8")) as Partial<ReviewSessionStructure>;
  if (raw.schemaVersion !== REVIEW_SESSION_SCHEMA_VERSION) {
    throw new Error(
      `unsupported review structure schemaVersion: ${String(raw.schemaVersion)} (expected ${REVIEW_SESSION_SCHEMA_VERSION})`,
    );
  }
  if (typeof raw.sessionId !== "string" || !raw.sessionId) {
    throw new Error("review structure missing sessionId");
  }
  if (!Array.isArray(raw.files)) {
    throw new Error("review structure missing files array");
  }
  return {
    schemaVersion: REVIEW_SESSION_SCHEMA_VERSION,
    sessionId: raw.sessionId,
    generatedAt: String(raw.generatedAt ?? ""),
    files: raw.files.map((file) => ({
      id: String(file.id ?? ""),
      path: String(file.path ?? ""),
      cl: String(file.cl ?? "default"),
      action: String(file.action ?? ""),
      additions: typeof file.additions === "number" ? file.additions : null,
      deletions: typeof file.deletions === "number" ? file.deletions : null,
    })),
  };
}

export function readReviewSession(
  workspaceDir: string,
  sessionId: string,
  isProcessAlive: (pid: number) => boolean = defaultIsProcessAlive,
): ReviewSessionSnapshot | null {
  const dir = reviewSessionDir(workspaceDir, sessionId);
  const manifestPath = path.join(dir, "manifest.json");
  if (!fs.existsSync(manifestPath)) {
    return null;
  }
  const manifest = readManifestFile(manifestPath);
  const runtime = readRuntimeFile(runtimePath(dir));
  const alive = runtime !== null && isProcessAlive(runtime.pid);
  return {
    dir,
    sessionId: manifest.sessionId,
    manifest,
    runtime,
    alive,
  };
}

export function listReviewSessions(input: ListReviewSessionsInput): ReviewSessionSnapshot[] {
  const root = reviewSessionsRoot(input.workspaceDir);
  if (!fs.existsSync(root)) {
    return [];
  }
  const isAlive = input.isProcessAlive ?? defaultIsProcessAlive;
  const out: ReviewSessionSnapshot[] = [];
  for (const entry of fs.readdirSync(root, { withFileTypes: true })) {
    if (!entry.isDirectory()) {
      continue;
    }
    try {
      const snap = readReviewSession(input.workspaceDir, entry.name, isAlive);
      if (snap) {
        out.push(snap);
      }
    } catch {
      // Malformed session dirs are doctor reclaim territory, not list failures.
    }
  }
  out.sort((a, b) => a.sessionId.localeCompare(b.sessionId));
  return out;
}

export type ReviewSessionReclaimAction =
  | "keep-live"
  | "keep-suspended"
  | "dispose-dead"
  | "remove-malformed";

export interface ReviewSessionReclaimItem {
  sessionId: string;
  path: string;
  action: ReviewSessionReclaimAction;
  detail: string;
  openTaskCount?: number;
  alive?: boolean;
}

export interface ReviewSessionReclaimScan {
  items: ReviewSessionReclaimItem[];
  liveCount: number;
  suspendedCount: number;
  deadCount: number;
  malformedCount: number;
}

export interface ReviewSessionReclaimResult extends ReviewSessionReclaimScan {
  removed: string[];
  suspendedIds: string[];
  failed: string[];
}

/**
 * Classify unified review sessions for doctor. Never treats a live pid as reclaimable.
 */
export function scanReviewSessionsForReclaim(input: {
  workspaceDir: string;
  isProcessAlive?: (pid: number) => boolean;
}): ReviewSessionReclaimScan {
  const root = reviewSessionsRoot(input.workspaceDir);
  const items: ReviewSessionReclaimItem[] = [];
  if (!fs.existsSync(root)) {
    return { items, liveCount: 0, suspendedCount: 0, deadCount: 0, malformedCount: 0 };
  }
  const isAlive = input.isProcessAlive ?? defaultIsProcessAlive;
  for (const entry of fs.readdirSync(root, { withFileTypes: true })) {
    if (!entry.isDirectory()) {
      continue;
    }
    const dir = path.join(root, entry.name);
    try {
      const snap = readReviewSession(input.workspaceDir, entry.name, isAlive);
      if (!snap) {
        items.push({
          sessionId: entry.name,
          path: dir,
          action: "remove-malformed",
          detail: "session directory is missing a readable manifest",
        });
        continue;
      }
      if (snap.alive) {
        items.push({
          sessionId: snap.sessionId,
          path: dir,
          action: "keep-live",
          detail: `runtime pid ${snap.runtime?.pid ?? "?"} is alive`,
          openTaskCount: snap.manifest.openTaskCount,
          alive: true,
        });
        continue;
      }
      if (snap.manifest.openTaskCount > 0 && !snap.runtime) {
        items.push({
          sessionId: snap.sessionId,
          path: dir,
          action: "keep-suspended",
          detail: `suspended with ${snap.manifest.openTaskCount} open task(s)`,
          openTaskCount: snap.manifest.openTaskCount,
          alive: false,
        });
        continue;
      }
      items.push({
        sessionId: snap.sessionId,
        path: dir,
        action: "dispose-dead",
        detail: snap.runtime
          ? `runtime pid ${snap.runtime.pid} is dead`
          : "no live runtime and no open tasks to preserve",
        openTaskCount: snap.manifest.openTaskCount,
        alive: false,
      });
    } catch (error) {
      const message = error instanceof Error ? error.message : String(error);
      items.push({
        sessionId: entry.name,
        path: dir,
        action: "remove-malformed",
        detail: message,
      });
    }
  }
  items.sort((a, b) => a.sessionId.localeCompare(b.sessionId));
  return {
    items,
    liveCount: items.filter((item) => item.action === "keep-live").length,
    suspendedCount: items.filter((item) => item.action === "keep-suspended").length,
    deadCount: items.filter((item) => item.action === "dispose-dead").length,
    malformedCount: items.filter((item) => item.action === "remove-malformed").length,
  };
}

export function reclaimReviewSessions(input: {
  workspaceDir: string;
  fix: boolean;
  isProcessAlive?: (pid: number) => boolean;
  now?: () => Date;
}): ReviewSessionReclaimResult {
  const scan = scanReviewSessionsForReclaim(input);
  const removed: string[] = [];
  const suspendedIds: string[] = [];
  const failed: string[] = [];
  if (!input.fix) {
    return { ...scan, removed, suspendedIds, failed };
  }
  for (const item of scan.items) {
    if (item.action === "keep-live" || item.action === "keep-suspended") {
      continue;
    }
    try {
      if (item.action === "remove-malformed") {
        fs.rmSync(item.path, { recursive: true, force: true });
        removed.push(item.sessionId);
        continue;
      }
      const outcome = disposeReviewSession({
        workspaceDir: input.workspaceDir,
        sessionId: item.sessionId,
        now: input.now,
      });
      if (outcome.outcome === "deleted" || outcome.outcome === "missing") {
        removed.push(item.sessionId);
      } else if (outcome.outcome === "suspended") {
        suspendedIds.push(item.sessionId);
      }
    } catch {
      failed.push(item.sessionId);
    }
  }
  return { ...scan, removed, suspendedIds, failed };
}

export function disposeReviewSession(input: DisposeReviewSessionInput): DisposeReviewSessionOutcome {
  const dir = reviewSessionDir(input.workspaceDir, input.sessionId);
  const manifestPath = path.join(dir, "manifest.json");
  if (!fs.existsSync(manifestPath)) {
    return { outcome: "missing", sessionId: input.sessionId };
  }
  const manifest = readManifestFile(manifestPath);
  clearReviewSessionRuntime(input.workspaceDir, input.sessionId);

  if (manifest.openTaskCount > 0) {
    const now = (input.now ?? (() => new Date()))().toISOString();
    writeManifest(dir, {
      ...manifest,
      status: "suspended",
      updatedAt: now,
      rev: manifest.rev + 1,
    });
    return {
      outcome: "suspended",
      sessionId: manifest.sessionId,
      openTaskCount: manifest.openTaskCount,
    };
  }

  fs.rmSync(dir, { recursive: true, force: true });
  return { outcome: "deleted", sessionId: manifest.sessionId };
}

export function defaultIsProcessAlive(pid: number): boolean {
  if (!Number.isInteger(pid) || pid <= 0) {
    return false;
  }
  try {
    process.kill(pid, 0);
    return true;
  } catch (error) {
    const code = (error as NodeJS.ErrnoException).code;
    // Windows can throw EPERM for a live process the caller cannot signal.
    if (code === "EPERM") {
      return true;
    }
    return false;
  }
}

function requireSessionDir(workspaceDir: string, sessionId: string): string {
  const dir = reviewSessionDir(workspaceDir, sessionId);
  if (!fs.existsSync(path.join(dir, "manifest.json"))) {
    throw new Error(`review session not found: ${sessionId}`);
  }
  return dir;
}

function runtimePath(sessionDir: string): string {
  return path.join(sessionDir, "runtime", "process.json");
}

function structurePath(sessionDir: string): string {
  return path.join(sessionDir, "structure.json");
}

function writeManifest(sessionDir: string, manifest: ReviewSessionManifest): void {
  atomicWriteFileSync(path.join(sessionDir, "manifest.json"), `${JSON.stringify(manifest)}\n`);
}

function readManifestFile(filePath: string): ReviewSessionManifest {
  const raw = JSON.parse(fs.readFileSync(filePath, "utf8")) as Partial<ReviewSessionManifest>;
  if (raw.schemaVersion !== REVIEW_SESSION_SCHEMA_VERSION) {
    throw new Error(
      `unsupported review session schemaVersion: ${String(raw.schemaVersion)} (expected ${REVIEW_SESSION_SCHEMA_VERSION})`,
    );
  }
  if (typeof raw.sessionId !== "string" || !raw.sessionId) {
    throw new Error("review session manifest missing sessionId");
  }
  if (raw.surface !== "vdiff" && raw.surface !== "tdiff") {
    throw new Error(`review session manifest has invalid surface: ${String(raw.surface)}`);
  }
  if (raw.status !== "running" && raw.status !== "suspended" && raw.status !== "closed") {
    throw new Error(`review session manifest has invalid status: ${String(raw.status)}`);
  }
  return {
    schemaVersion: REVIEW_SESSION_SCHEMA_VERSION,
    sessionId: raw.sessionId,
    surface: raw.surface,
    status: raw.status,
    createdAt: String(raw.createdAt ?? ""),
    updatedAt: String(raw.updatedAt ?? ""),
    repoRoot: String(raw.repoRoot ?? ""),
    cwd: String(raw.cwd ?? ""),
    openTaskCount: Number(raw.openTaskCount ?? 0),
    rev: Number(raw.rev ?? 0),
    ...(typeof raw.title === "string" ? { title: raw.title } : {}),
  };
}

function readRuntimeFile(filePath: string): ReviewSessionRuntime | null {
  if (!fs.existsSync(filePath)) {
    return null;
  }
  const raw = JSON.parse(fs.readFileSync(filePath, "utf8")) as Partial<ReviewSessionRuntime>;
  if (raw.schemaVersion !== REVIEW_SESSION_SCHEMA_VERSION) {
    throw new Error(
      `unsupported review session runtime schemaVersion: ${String(raw.schemaVersion)} (expected ${REVIEW_SESSION_SCHEMA_VERSION})`,
    );
  }
  if (raw.kind !== "vdiff-worker" && raw.kind !== "tdiff-process") {
    throw new Error(`review session runtime has invalid kind: ${String(raw.kind)}`);
  }
  if (!Number.isInteger(raw.pid)) {
    throw new Error("review session runtime missing pid");
  }
  const capabilities = Array.isArray(raw.capabilities)
    ? raw.capabilities.filter((value): value is string => typeof value === "string" && value.length > 0)
    : undefined;
  return {
    schemaVersion: REVIEW_SESSION_SCHEMA_VERSION,
    kind: raw.kind,
    pid: raw.pid as number,
    startedAt: String(raw.startedAt ?? ""),
    heartbeatAt: String(raw.heartbeatAt ?? ""),
    ...(typeof raw.url === "string" ? { url: raw.url } : {}),
    ...(capabilities && capabilities.length > 0 ? { capabilities } : {}),
  };
}

function sanitizeSessionId(sessionId: string): string {
  return sessionId.trim().replace(/[^a-zA-Z0-9._-]+/g, "-");
}
