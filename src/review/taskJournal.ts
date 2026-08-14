/**
 * Append-only review task journal over a session's journal.ndjson.
 *
 * WHY: agents pull human review work through claim/lease semantics instead of
 * hanging on a UI event stream. The journal is the source of truth; openTaskCount
 * on the session manifest is a derived cache for lifecycle dispose/suspend.
 *
 * INVARIANT: task state folds only from journal events. Diff changes never
 * auto-resolve a task. Claims have no auto-expiry by default because lease
 * duration is unmeasured; ownership ends only on release or resolve until a
 * measured lease policy lands.
 */

import path from "node:path";

import { atomicWriteFileSync } from "../platform/atomicWrite.js";
import { fs } from "../platform/hostFs.js";
import {
  REVIEW_SESSION_SCHEMA_VERSION,
  readReviewSession,
  reviewSessionDir,
  type ReviewSessionManifest,
} from "./sessionStore.js";

export const REVIEW_TASK_SCHEMA_VERSION = 1 as const;

export type ReviewTaskState = "waiting" | "claimed" | "replied" | "resolved";

export type ReviewTaskEventType =
  | "task.created"
  | "task.claimed"
  | "task.released"
  | "task.replied"
  | "task.resolved";

export interface ReviewTaskAnchor {
  file?: string;
  line?: number;
  hunkId?: string;
}

/**
 * Normalize a human/agent note anchor.
 * INVARIANT: line and hunkId require a file path so agents can locate the target.
 */
export function normalizeReviewTaskAnchor(input: {
  file?: string;
  line?: string | number;
  hunkId?: string;
}): ReviewTaskAnchor | undefined {
  const file = input.file?.trim() || undefined;
  const hunkId = input.hunkId?.trim() || undefined;
  let line: number | undefined;
  if (input.line !== undefined && input.line !== null && String(input.line).trim() !== "") {
    const parsed = typeof input.line === "number" ? input.line : Number(String(input.line).trim());
    if (!Number.isInteger(parsed) || parsed < 1) {
      throw new Error("review note line must be a positive integer");
    }
    line = parsed;
  }
  if ((line !== undefined || hunkId) && !file) {
    throw new Error("review note -l/-k require -f <file>");
  }
  if (!file && line === undefined && !hunkId) {
    return undefined;
  }
  return {
    ...(file ? { file } : {}),
    ...(line !== undefined ? { line } : {}),
    ...(hunkId ? { hunkId } : {}),
  };
}

export interface ReviewTaskEventBase {
  schemaVersion: typeof REVIEW_TASK_SCHEMA_VERSION;
  type: ReviewTaskEventType;
  ts: string;
  taskId: string;
  actor?: string;
  message?: string;
  reason?: string;
  body?: string;
  anchor?: ReviewTaskAnchor;
  rev?: number;
}

export type ReviewTaskEvent = ReviewTaskEventBase;

export interface ReviewTask {
  taskId: string;
  state: ReviewTaskState;
  body: string;
  createdAt: string;
  updatedAt: string;
  anchor?: ReviewTaskAnchor;
  actor?: string;
  claimedBy?: string;
  claimedAt?: string;
  lastMessage?: string;
  lastReason?: string;
}

export interface PostReviewTaskInput {
  workspaceDir: string;
  sessionId: string;
  body: string;
  taskId?: string;
  actor?: string;
  anchor?: ReviewTaskAnchor;
  now?: () => Date;
}

export interface ListReviewTasksInput {
  workspaceDir: string;
  sessionId: string;
  state?: ReviewTaskState | ReviewTaskState[];
}

export interface ClaimReviewTaskInput {
  workspaceDir: string;
  sessionId: string;
  taskId?: string;
  actor?: string;
  ifMatchRev?: number;
  now?: () => Date;
}

export interface TaskMutationInput {
  workspaceDir: string;
  sessionId: string;
  taskId: string;
  actor?: string;
  message?: string;
  reason?: string;
  ifMatchRev?: number;
  now?: () => Date;
}

export class ReviewTaskConflictError extends Error {
  readonly code = "review-task-conflict";
  constructor(message: string) {
    super(message);
    this.name = "ReviewTaskConflictError";
  }
}

export class ReviewTaskNotFoundError extends Error {
  readonly code = "review-task-not-found";
  constructor(message: string) {
    super(message);
    this.name = "ReviewTaskNotFoundError";
  }
}

export class ReviewTaskStateError extends Error {
  readonly code = "review-task-state";
  constructor(message: string) {
    super(message);
    this.name = "ReviewTaskStateError";
  }
}

export function postReviewTask(input: PostReviewTaskInput): ReviewTask {
  const session = requireSession(input.workspaceDir, input.sessionId);
  const now = isoNow(input.now);
  const taskId = sanitizeTaskId(input.taskId ?? mintTaskId(now));
  const body = input.body.trim();
  if (!body) {
    throw new Error("review task body is required");
  }
  const existing = projectTasks(readJournalEvents(session.dir)).get(taskId);
  if (existing) {
    throw new ReviewTaskStateError(`review task already exists: ${taskId}`);
  }

  appendEvent(session.dir, {
    schemaVersion: REVIEW_TASK_SCHEMA_VERSION,
    type: "task.created",
    ts: now,
    taskId,
    body,
    ...(input.actor ? { actor: input.actor } : {}),
    ...(input.anchor ? { anchor: input.anchor } : {}),
    rev: session.manifest.rev,
  });

  const openTaskCount = countOpenTasks(session.dir);
  bumpManifest(session.dir, session.manifest, { openTaskCount, now });
  return requireTask(session.dir, taskId);
}

export function listReviewTasks(input: ListReviewTasksInput): ReviewTask[] {
  const session = requireSession(input.workspaceDir, input.sessionId);
  const tasks = [...projectTasks(readJournalEvents(session.dir)).values()];
  tasks.sort((a, b) => a.createdAt.localeCompare(b.createdAt) || a.taskId.localeCompare(b.taskId));
  if (!input.state) {
    return tasks;
  }
  const allowed = new Set(Array.isArray(input.state) ? input.state : [input.state]);
  return tasks.filter((task) => allowed.has(task.state));
}

export function claimReviewTask(input: ClaimReviewTaskInput): ReviewTask {
  const session = requireSession(input.workspaceDir, input.sessionId);
  assertIfMatch(session.manifest.rev, input.ifMatchRev);
  const now = isoNow(input.now);
  const tasks = projectTasks(readJournalEvents(session.dir));
  const task = input.taskId
    ? tasks.get(sanitizeTaskId(input.taskId))
    : [...tasks.values()]
      .filter((entry) => entry.state === "waiting")
      .sort((a, b) => a.createdAt.localeCompare(b.createdAt) || a.taskId.localeCompare(b.taskId))[0];

  if (!task) {
    throw new ReviewTaskNotFoundError(
      input.taskId
        ? `review task not found: ${input.taskId}`
        : "review inbox has no waiting task",
    );
  }
  if (task.state !== "waiting") {
    throw new ReviewTaskStateError(
      `review task ${task.taskId} is ${task.state}, not waiting`,
    );
  }

  const actor = input.actor?.trim() || "agent";
  appendEvent(session.dir, {
    schemaVersion: REVIEW_TASK_SCHEMA_VERSION,
    type: "task.claimed",
    ts: now,
    taskId: task.taskId,
    actor,
    rev: session.manifest.rev,
  });
  const openTaskCount = countOpenTasks(session.dir);
  bumpManifest(session.dir, session.manifest, { openTaskCount, now });
  return requireTask(session.dir, task.taskId);
}

export function releaseReviewTask(input: TaskMutationInput): ReviewTask {
  return mutateOwnedTask(input, "task.released", ["claimed", "replied"], (event, message) => {
    const reason = (input.reason ?? message ?? "").trim();
    if (!reason) {
      throw new Error("review task release requires -m <reason>");
    }
    event.reason = reason;
    event.message = reason;
  });
}

export function replyReviewTask(input: TaskMutationInput): ReviewTask {
  return mutateOwnedTask(input, "task.replied", ["claimed", "replied"], (event, message) => {
    const text = (message ?? "").trim();
    if (!text) {
      throw new Error("review task reply requires -m <text>");
    }
    event.message = text;
  });
}

export function resolveReviewTask(input: TaskMutationInput): ReviewTask {
  return mutateOwnedTask(input, "task.resolved", ["claimed", "replied", "waiting"], (event, message) => {
    const text = (message ?? "").trim();
    if (text) {
      event.message = text;
    }
  });
}

function mutateOwnedTask(
  input: TaskMutationInput,
  type: Extract<ReviewTaskEventType, "task.released" | "task.replied" | "task.resolved">,
  allowedStates: readonly ReviewTaskState[],
  decorate: (event: ReviewTaskEvent, message: string | undefined) => void,
): ReviewTask {
  const session = requireSession(input.workspaceDir, input.sessionId);
  assertIfMatch(session.manifest.rev, input.ifMatchRev);
  const now = isoNow(input.now);
  const taskId = sanitizeTaskId(input.taskId);
  const task = projectTasks(readJournalEvents(session.dir)).get(taskId);
  if (!task) {
    throw new ReviewTaskNotFoundError(`review task not found: ${taskId}`);
  }
  if (!allowedStates.includes(task.state)) {
    throw new ReviewTaskStateError(
      `review task ${taskId} is ${task.state}; cannot apply ${type}`,
    );
  }
  if ((type === "task.released" || type === "task.replied") && task.state === "waiting") {
    throw new ReviewTaskStateError(`review task ${taskId} is waiting; claim it first`);
  }

  const actor = input.actor?.trim() || "agent";
  const event: ReviewTaskEvent = {
    schemaVersion: REVIEW_TASK_SCHEMA_VERSION,
    type,
    ts: now,
    taskId,
    actor,
    rev: session.manifest.rev,
  };
  decorate(event, input.message);
  appendEvent(session.dir, event);
  const openTaskCount = countOpenTasks(session.dir);
  bumpManifest(session.dir, session.manifest, { openTaskCount, now });
  return requireTask(session.dir, taskId);
}

function requireSession(workspaceDir: string, sessionId: string): {
  dir: string;
  manifest: ReviewSessionManifest;
} {
  const snap = readReviewSession(workspaceDir, sessionId);
  if (!snap) {
    throw new Error(`review session not found: ${sessionId}`);
  }
  return { dir: snap.dir, manifest: snap.manifest };
}

function requireTask(sessionDir: string, taskId: string): ReviewTask {
  const task = projectTasks(readJournalEvents(sessionDir)).get(taskId);
  if (!task) {
    throw new ReviewTaskNotFoundError(`review task not found: ${taskId}`);
  }
  return task;
}

function countOpenTasks(sessionDir: string): number {
  let open = 0;
  for (const task of projectTasks(readJournalEvents(sessionDir)).values()) {
    if (task.state !== "resolved") {
      open += 1;
    }
  }
  return open;
}

function projectTasks(events: readonly ReviewTaskEvent[]): Map<string, ReviewTask> {
  const tasks = new Map<string, ReviewTask>();
  for (const event of events) {
    if (event.type === "task.created") {
      tasks.set(event.taskId, {
        taskId: event.taskId,
        state: "waiting",
        body: String(event.body ?? ""),
        createdAt: event.ts,
        updatedAt: event.ts,
        ...(event.actor ? { actor: event.actor } : {}),
        ...(event.anchor ? { anchor: event.anchor } : {}),
      });
      continue;
    }
    const task = tasks.get(event.taskId);
    if (!task) {
      continue;
    }
    task.updatedAt = event.ts;
    if (event.type === "task.claimed") {
      task.state = "claimed";
      task.claimedBy = event.actor;
      task.claimedAt = event.ts;
      task.lastReason = undefined;
      continue;
    }
    if (event.type === "task.released") {
      task.state = "waiting";
      task.claimedBy = undefined;
      task.claimedAt = undefined;
      task.lastReason = event.reason ?? event.message;
      continue;
    }
    if (event.type === "task.replied") {
      task.state = "replied";
      task.lastMessage = event.message;
      if (event.actor) {
        task.claimedBy = event.actor;
      }
      continue;
    }
    if (event.type === "task.resolved") {
      task.state = "resolved";
      if (event.message) {
        task.lastMessage = event.message;
      }
      task.claimedBy = undefined;
      task.claimedAt = undefined;
    }
  }
  return tasks;
}

function readJournalEvents(sessionDir: string): ReviewTaskEvent[] {
  const journalPath = path.join(sessionDir, "journal.ndjson");
  if (!fs.existsSync(journalPath)) {
    return [];
  }
  const text = fs.readFileSync(journalPath, "utf8");
  if (!text.trim()) {
    return [];
  }
  const events: ReviewTaskEvent[] = [];
  for (const line of text.split(/\r?\n/)) {
    if (!line.trim()) {
      continue;
    }
    try {
      const raw = JSON.parse(line) as Partial<ReviewTaskEvent>;
      if (raw.schemaVersion !== REVIEW_TASK_SCHEMA_VERSION) {
        continue;
      }
      if (
        raw.type !== "task.created"
        && raw.type !== "task.claimed"
        && raw.type !== "task.released"
        && raw.type !== "task.replied"
        && raw.type !== "task.resolved"
      ) {
        continue;
      }
      if (typeof raw.taskId !== "string" || !raw.taskId) {
        continue;
      }
      events.push({
        schemaVersion: REVIEW_TASK_SCHEMA_VERSION,
        type: raw.type,
        ts: String(raw.ts ?? ""),
        taskId: raw.taskId,
        ...(typeof raw.actor === "string" ? { actor: raw.actor } : {}),
        ...(typeof raw.message === "string" ? { message: raw.message } : {}),
        ...(typeof raw.reason === "string" ? { reason: raw.reason } : {}),
        ...(typeof raw.body === "string" ? { body: raw.body } : {}),
        ...(raw.anchor && typeof raw.anchor === "object" ? { anchor: raw.anchor as ReviewTaskAnchor } : {}),
        ...(typeof raw.rev === "number" ? { rev: raw.rev } : {}),
      });
    } catch {
      // Malformed journal lines are doctor territory; skip for projection.
    }
  }
  return events;
}

function appendEvent(sessionDir: string, event: ReviewTaskEvent): void {
  const journalPath = path.join(sessionDir, "journal.ndjson");
  fs.mkdirSync(sessionDir, { recursive: true });
  fs.appendFileSync(journalPath, `${JSON.stringify(event)}\n`, "utf8");
}

function bumpManifest(
  sessionDir: string,
  manifest: ReviewSessionManifest,
  opts: { openTaskCount: number; now: string },
): void {
  const next: ReviewSessionManifest = {
    ...manifest,
    openTaskCount: opts.openTaskCount,
    updatedAt: opts.now,
    rev: manifest.rev + 1,
    schemaVersion: REVIEW_SESSION_SCHEMA_VERSION,
  };
  atomicWriteFileSync(path.join(sessionDir, "manifest.json"), `${JSON.stringify(next)}\n`);
}

function assertIfMatch(currentRev: number, ifMatchRev: number | undefined): void {
  if (ifMatchRev === undefined) {
    return;
  }
  if (ifMatchRev !== currentRev) {
    throw new ReviewTaskConflictError(
      `review session rev mismatch: expected ${ifMatchRev}, current ${currentRev}`,
    );
  }
}

function isoNow(now?: () => Date): string {
  return (now ?? (() => new Date()))().toISOString();
}

function mintTaskId(nowIso: string): string {
  const stamp = nowIso.replace(/[^0-9]/g, "").slice(0, 14);
  const rand = Math.floor(Math.random() * 36 ** 4).toString(36).padStart(4, "0");
  return `t-${stamp}-${rand}`;
}

function sanitizeTaskId(taskId: string): string {
  const cleaned = taskId.trim().replace(/[^a-zA-Z0-9._-]+/g, "-");
  if (!cleaned) {
    throw new Error("review task id is required");
  }
  return cleaned;
}

// Keep unused import reference honest for path helper consumers/tests.
export function taskJournalPath(workspaceDir: string, sessionId: string): string {
  return path.join(reviewSessionDir(workspaceDir, sessionId), "journal.ndjson");
}
