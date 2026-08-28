/**
 * Append-only review thread journal over a session's journal.ndjson.
 *
 * WHY: humans and agents need multi-turn note/reply threads on one spatial
 * anchor, with conversation status separate from agent claim ownership.
 *
 * INVARIANT:
 * - One thread id owns an ordered messages[] transcript.
 * - Conversation status is active | resolved | abandoned.
 * - Claim is optional ownership on an active thread; it does not replace status.
 * - Human messages may append anytime; on resolved/abandoned they reopen active.
 * - Agent messages require an active claimed thread.
 * - Diff changes never auto-resolve a thread.
 * - openTaskCount counts status===active only.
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
import { isObjectOrNull, isRuntimeNumber, isRuntimeString } from "../domain/runtime-type.js";

export const REVIEW_TASK_SCHEMA_VERSION = 1 as const;

/** Conversation lifecycle status (human-facing). */
export type ReviewThreadStatus = "active" | "resolved" | "abandoned";

/** Agent queue projection derived from status + claim + last message role. */
export type ReviewQueueState = "waiting" | "claimed" | "idle";

/** @deprecated Use ReviewThreadStatus / ReviewQueueState. Kept for filter aliases. */
export type ReviewTaskState = ReviewThreadStatus | ReviewQueueState | "replied";

export type ReviewMessageRole = "human" | "agent";

export type ReviewTaskEventType =
  | "task.created"
  | "task.message"
  | "task.claimed"
  | "task.released"
  | "task.replied"
  | "task.resolved"
  | "task.abandoned";

export interface ReviewTaskAnchor {
  file?: string;
  line?: number;
  hunkId?: string;
}

type ReviewTaskFinalizeInput = Omit<
  ReviewTask,
  "threadId" | "state" | "queue" | "needsAgent" | "lastMessage" | "lastRole"
> & Partial<Pick<ReviewTask, "lastMessage" | "lastReason">>;

interface ReviewSessionHandle {
  dir: string;
  manifest: ReviewSessionManifest;
}

export function normalizeReviewTaskAnchor(input: {
  file?: string;
  line?: string | number;
  hunkId?: string;
}): ReviewTaskAnchor | undefined {
  const file = input.file?.trim() || undefined;
  const hunkId = input.hunkId?.trim() || undefined;
  let line: number | undefined;
  if (input.line !== undefined && input.line !== null && String(input.line).trim() !== "") {
    const parsed = isRuntimeNumber(input.line) ? input.line : Number(String(input.line).trim());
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
  const anchor: ReviewTaskAnchor = {};
  if (file) {
    anchor.file = file;
  }
  if (line !== undefined) {
    anchor.line = line;
  }
  if (hunkId) {
    anchor.hunkId = hunkId;
  }
  return anchor;
}

export interface ReviewTaskEventBase {
  schemaVersion: typeof REVIEW_TASK_SCHEMA_VERSION;
  type: ReviewTaskEventType;
  ts: string;
  taskId: string;
  actor?: string;
  role?: ReviewMessageRole;
  messageId?: string;
  message?: string;
  reason?: string;
  body?: string;
  anchor?: ReviewTaskAnchor;
  rev?: number;
}

export type ReviewTaskEvent = ReviewTaskEventBase;

export interface ReviewThreadMessage {
  messageId: string;
  ts: string;
  role: ReviewMessageRole;
  actor: string;
  body: string;
}

/**
 * Projected review thread.
 * taskId is the stable thread id (CLI still says task for claim/reply targets).
 */
export interface ReviewTask {
  taskId: string;
  threadId: string;
  /** Conversation status. */
  status: ReviewThreadStatus;
  /**
   * Legacy single-field state for older callers/tests:
   * waiting | claimed | idle mapped from queue; resolved | abandoned from status.
   * "replied" is never written for new events; old journals may still fold to active+idle.
   */
  state: ReviewTaskState;
  queue: ReviewQueueState;
  needsAgent: boolean;
  messages: ReviewThreadMessage[];
  /** First message body (usually the opening human note). */
  body: string;
  createdAt: string;
  updatedAt: string;
  anchor?: ReviewTaskAnchor;
  actor?: string;
  claimedBy?: string;
  claimedAt?: string;
  lastMessage?: string;
  lastRole?: ReviewMessageRole;
  lastReason?: string;
}

export interface PostReviewTaskInput {
  workspaceDir: string;
  sessionId: string;
  body: string;
  /** When set and the thread exists, append a human message (reopens if closed). */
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

/**
 * Create a thread or append a human message to an existing thread.
 * Existing resolved/abandoned threads reopen to active.
 */
export function postReviewTask(input: PostReviewTaskInput): ReviewTask {
  const session = requireSession(input.workspaceDir, input.sessionId);
  const now = isoNow(input.now);
  const body = input.body.trim();
  if (!body) {
    throw new Error("review task body is required");
  }
  const actor = input.actor?.trim() || "human";
  const tasks = projectTasks(readJournalEvents(session.dir));

  if (input.taskId) {
    const taskId = sanitizeTaskId(input.taskId);
    const existing = tasks.get(taskId);
    if (existing) {
      appendEvent(session.dir, {
        schemaVersion: REVIEW_TASK_SCHEMA_VERSION,
        type: "task.message",
        ts: now,
        taskId,
        role: "human",
        actor,
        messageId: mintMessageId(now, "h"),
        message: body,
        body,
        rev: session.manifest.rev,
      });
      const openTaskCount = countOpenTasks(session.dir);
      bumpManifest(session.dir, session.manifest, { openTaskCount, now });
      return requireTask(session.dir, taskId);
    }
    appendCreated(session.dir, session.manifest, {
      taskId,
      body,
      actor,
      anchor: input.anchor,
      now,
    });
    return requireTask(session.dir, taskId);
  }

  const taskId = mintTaskId(now);
  appendCreated(session.dir, session.manifest, {
    taskId,
    body,
    actor,
    anchor: input.anchor,
    now,
  });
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
  return tasks.filter((task) => matchesStateFilter(task, allowed));
}

export function claimReviewTask(input: ClaimReviewTaskInput): ReviewTask {
  const session = requireSession(input.workspaceDir, input.sessionId);
  assertIfMatch(session.manifest.rev, input.ifMatchRev);
  const now = isoNow(input.now);
  const tasks = projectTasks(readJournalEvents(session.dir));
  const task = input.taskId
    ? tasks.get(sanitizeTaskId(input.taskId))
    : [...tasks.values()]
      .filter((entry) => entry.needsAgent && !entry.claimedBy)
      .sort((a, b) => a.createdAt.localeCompare(b.createdAt) || a.taskId.localeCompare(b.taskId))[0];

  if (!task) {
    throw new ReviewTaskNotFoundError(
      input.taskId
        ? `review task not found: ${input.taskId}`
        : "review inbox has no waiting task",
    );
  }
  if (task.status !== "active") {
    throw new ReviewTaskStateError(
      `review task ${task.taskId} is ${task.status}, not active`,
    );
  }
  if (task.claimedBy) {
    throw new ReviewTaskStateError(
      `review task ${task.taskId} is claimed by ${task.claimedBy}`,
    );
  }
  if (!task.needsAgent) {
    throw new ReviewTaskStateError(
      `review task ${task.taskId} does not need an agent reply`,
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
  return mutateOwnedTask(input, "task.released", (event, message) => {
    const reason = (input.reason ?? message ?? "").trim();
    if (!reason) {
      throw new Error("review task release requires -m <reason>");
    }
    event.reason = reason;
    event.message = reason;
  });
}

export function replyReviewTask(input: TaskMutationInput): ReviewTask {
  return mutateOwnedTask(input, "task.replied", (event, message) => {
    const text = (message ?? "").trim();
    if (!text) {
      throw new Error("review task reply requires -m <text>");
    }
    event.message = text;
    event.body = text;
    event.role = "agent";
    event.messageId = mintMessageId(event.ts, "a");
  });
}

export function resolveReviewTask(input: TaskMutationInput): ReviewTask {
  return mutateTerminal(input, "task.resolved");
}

export function abandonReviewTask(input: TaskMutationInput): ReviewTask {
  return mutateTerminal(input, "task.abandoned");
}

function mutateTerminal(
  input: TaskMutationInput,
  type: "task.resolved" | "task.abandoned",
): ReviewTask {
  const session = requireSession(input.workspaceDir, input.sessionId);
  assertIfMatch(session.manifest.rev, input.ifMatchRev);
  const now = isoNow(input.now);
  const taskId = sanitizeTaskId(input.taskId);
  const task = projectTasks(readJournalEvents(session.dir)).get(taskId);
  if (!task) {
    throw new ReviewTaskNotFoundError(`review task not found: ${taskId}`);
  }
  if (task.status !== "active" && task.status !== "resolved" && task.status !== "abandoned") {
    throw new ReviewTaskStateError(`review task ${taskId} cannot apply ${type}`);
  }
  // Idempotent no-op style: allow resolve/abandon from active only.
  if (task.status !== "active") {
    throw new ReviewTaskStateError(
      `review task ${taskId} is ${task.status}; reopen with a human note before ${type === "task.resolved" ? "resolve" : "abandon"}`,
    );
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
  const text = (input.message ?? "").trim();
  if (text) {
    event.message = text;
  }
  if (type === "task.abandoned") {
    const reason = (input.reason ?? text).trim();
    if (reason) {
      event.reason = reason;
    }
  }
  appendEvent(session.dir, event);
  const openTaskCount = countOpenTasks(session.dir);
  bumpManifest(session.dir, session.manifest, { openTaskCount, now });
  return requireTask(session.dir, taskId);
}

function mutateOwnedTask(
  input: TaskMutationInput,
  type: Extract<ReviewTaskEventType, "task.released" | "task.replied">,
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
  if (task.status !== "active") {
    throw new ReviewTaskStateError(
      `review task ${taskId} is ${task.status}; claim/reply only work on active threads`,
    );
  }
  if (!task.claimedBy) {
    throw new ReviewTaskStateError(`review task ${taskId} is not claimed; claim it first`);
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

function appendCreated(
  sessionDir: string,
  manifest: ReviewSessionManifest,
  opts: {
    taskId: string;
    body: string;
    actor: string;
    anchor?: ReviewTaskAnchor;
    now: string;
  },
): void {
  const messageId = mintMessageId(opts.now, "h");
  const event: ReviewTaskEvent = {
    schemaVersion: REVIEW_TASK_SCHEMA_VERSION,
    type: "task.created",
    ts: opts.now,
    taskId: opts.taskId,
    body: opts.body,
    message: opts.body,
    messageId,
    role: "human",
    actor: opts.actor,
    rev: manifest.rev,
  };
  if (opts.anchor) {
    event.anchor = opts.anchor;
  }
  appendEvent(sessionDir, event);
  const openTaskCount = countOpenTasks(sessionDir);
  bumpManifest(sessionDir, manifest, { openTaskCount, now: opts.now });
}

function requireSession(workspaceDir: string, sessionId: string): ReviewSessionHandle {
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
    if (task.status === "active") {
      open += 1;
    }
  }
  return open;
}

function matchesStateFilter(task: ReviewTask, allowed: Set<ReviewTaskState>): boolean {
  if (allowed.has(task.status)) {
    return true;
  }
  if (allowed.has(task.queue)) {
    return true;
  }
  // Legacy alias: replied ~= active thread whose last speaker was agent.
  if (allowed.has("replied") && task.status === "active" && task.lastRole === "agent") {
    return true;
  }
  return false;
}

function projectTasks(events: readonly ReviewTaskEvent[]): Map<string, ReviewTask> {
  const tasks = new Map<string, ReviewTask>();
  for (const event of events) {
    if (event.type === "task.created") {
      const body = String(event.body ?? event.message ?? "");
      const actor = event.actor?.trim() || "human";
      const messageId = event.messageId ?? `${event.taskId}-m0`;
      const msg: ReviewThreadMessage = {
        messageId,
        ts: event.ts,
        role: "human",
        actor,
        body,
      };
      const createdTask: ReviewTaskFinalizeInput = {
        taskId: event.taskId,
        status: "active",
        messages: [msg],
        body,
        createdAt: event.ts,
        updatedAt: event.ts,
        actor,
      };
      if (event.anchor) {
        createdTask.anchor = event.anchor;
      }
      tasks.set(event.taskId, finalizeTask(createdTask));
      continue;
    }

    const task = tasks.get(event.taskId);
    if (!task) {
      continue;
    }

    if (event.type === "task.message") {
      const role: ReviewMessageRole = event.role === "agent" ? "agent" : "human";
      const body = String(event.message ?? event.body ?? "").trim();
      if (!body) {
        continue;
      }
      const actor = event.actor?.trim() || (role === "agent" ? "agent" : "human");
      task.messages.push({
        messageId: event.messageId ?? `${event.taskId}-m${task.messages.length}`,
        ts: event.ts,
        role,
        actor,
        body,
      });
      // Human (or any) message on a closed thread reopens it.
      if (task.status !== "active") {
        task.status = "active";
        task.claimedBy = undefined;
        task.claimedAt = undefined;
        task.lastReason = undefined;
      }
      task.updatedAt = event.ts;
      tasks.set(event.taskId, finalizeTask(task));
      continue;
    }

    if (event.type === "task.claimed") {
      if (task.status === "active") {
        task.claimedBy = event.actor?.trim() || "agent";
        task.claimedAt = event.ts;
        task.lastReason = undefined;
        task.updatedAt = event.ts;
        tasks.set(event.taskId, finalizeTask(task));
      }
      continue;
    }

    if (event.type === "task.released") {
      if (task.status === "active") {
        task.claimedBy = undefined;
        task.claimedAt = undefined;
        task.lastReason = event.reason ?? event.message;
        task.updatedAt = event.ts;
        tasks.set(event.taskId, finalizeTask(task));
      }
      continue;
    }

    if (event.type === "task.replied") {
      // Legacy + current agent reply: append agent message; keep claim.
      const body = String(event.message ?? event.body ?? "").trim();
      if (body) {
        const actor = event.actor?.trim() || task.claimedBy || "agent";
        task.messages.push({
          messageId: event.messageId ?? `${event.taskId}-m${task.messages.length}`,
          ts: event.ts,
          role: "agent",
          actor,
          body,
        });
      }
      if (event.actor) {
        task.claimedBy = event.actor;
      }
      if (!task.claimedAt) {
        task.claimedAt = event.ts;
      }
      task.status = "active";
      task.updatedAt = event.ts;
      tasks.set(event.taskId, finalizeTask(task));
      continue;
    }

    if (event.type === "task.resolved") {
      task.status = "resolved";
      task.claimedBy = undefined;
      task.claimedAt = undefined;
      if (event.message) {
        // Optional closing note is not a transcript message unless body-like;
        // keep as lastReason/lastMessage metadata only when no separate message event.
        task.lastReason = undefined;
      }
      task.updatedAt = event.ts;
      // Surface resolve text on projection without forcing a fake speaker turn.
      const closed = finalizeTask(task);
      if (event.message) {
        closed.lastMessage = event.message;
      }
      tasks.set(event.taskId, closed);
      continue;
    }

    if (event.type === "task.abandoned") {
      task.status = "abandoned";
      task.claimedBy = undefined;
      task.claimedAt = undefined;
      task.lastReason = event.reason ?? event.message;
      task.updatedAt = event.ts;
      const closed = finalizeTask(task);
      if (event.message) {
        closed.lastMessage = event.message;
      }
      tasks.set(event.taskId, closed);
    }
  }
  return tasks;
}

function finalizeTask(task: ReviewTaskFinalizeInput): ReviewTask {
  const last = task.messages[task.messages.length - 1];
  const lastRole = last?.role;
  // Prefer the transcript tip. Callers may override lastMessage after finalize
  // for terminal resolve/abandon notes that are not transcript turns.
  const lastMessage = last?.body ?? task.lastMessage;
  const needsAgent =
    task.status === "active"
    && lastRole === "human"
    && !task.claimedBy;
  let queue: ReviewQueueState = "idle";
  if (task.status === "active") {
    if (task.claimedBy) {
      queue = "claimed";
    } else if (needsAgent) {
      queue = "waiting";
    } else {
      queue = "idle";
    }
  }
  // Legacy state field: prefer queue labels while active; else status.
  const state: ReviewTaskState =
    task.status === "active" ? queue : task.status;

  const projected: ReviewTask = {
    taskId: task.taskId,
    threadId: task.taskId,
    status: task.status,
    state,
    queue,
    needsAgent,
    messages: task.messages,
    body: task.body || task.messages[0]?.body || "",
    createdAt: task.createdAt,
    updatedAt: task.updatedAt,
  };
  if (task.anchor) {
    projected.anchor = task.anchor;
  }
  if (task.actor) {
    projected.actor = task.actor;
  }
  if (task.claimedBy) {
    projected.claimedBy = task.claimedBy;
  }
  if (task.claimedAt) {
    projected.claimedAt = task.claimedAt;
  }
  if (lastMessage) {
    projected.lastMessage = lastMessage;
  }
  if (lastRole) {
    projected.lastRole = lastRole;
  }
  if (task.lastReason) {
    projected.lastReason = task.lastReason;
  }
  return projected;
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
      const raw = /* SAFETY: asserted as Partial<ReviewTaskEvent>. */ JSON.parse(line) as Partial<ReviewTaskEvent>;
      if (raw.schemaVersion !== REVIEW_TASK_SCHEMA_VERSION) {
        continue;
      }
      if (
        raw.type !== "task.created"
        && raw.type !== "task.message"
        && raw.type !== "task.claimed"
        && raw.type !== "task.released"
        && raw.type !== "task.replied"
        && raw.type !== "task.resolved"
        && raw.type !== "task.abandoned"
      ) {
        continue;
      }
      if (!isRuntimeString(raw.taskId) || !raw.taskId) {
        continue;
      }
      const role =
        raw.role === "human" || raw.role === "agent"
          ? raw.role
          : undefined;
      const event: ReviewTaskEvent = {
        schemaVersion: REVIEW_TASK_SCHEMA_VERSION,
        type: raw.type,
        ts: String(raw.ts ?? ""),
        taskId: raw.taskId,
      };
      if (isRuntimeString(raw.actor)) {
        event.actor = raw.actor;
      }
      if (role) {
        event.role = role;
      }
      if (isRuntimeString(raw.messageId)) {
        event.messageId = raw.messageId;
      }
      if (isRuntimeString(raw.message)) {
        event.message = raw.message;
      }
      if (isRuntimeString(raw.reason)) {
        event.reason = raw.reason;
      }
      if (isRuntimeString(raw.body)) {
        event.body = raw.body;
      }
      if (isObjectOrNull(raw.anchor) && raw.anchor !== null) {
        event.anchor = raw.anchor;
      }
      if (isRuntimeNumber(raw.rev)) {
        event.rev = raw.rev;
      }
      events.push(event);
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

function mintMessageId(nowIso: string, prefix: string): string {
  const stamp = nowIso.replace(/[^0-9]/g, "").slice(0, 17);
  const rand = Math.floor(Math.random() * 36 ** 3).toString(36).padStart(3, "0");
  return `${prefix}-${stamp}-${rand}`;
}

function sanitizeTaskId(taskId: string): string {
  const cleaned = taskId.trim().replace(/[^a-zA-Z0-9._-]+/g, "-");
  if (!cleaned) {
    throw new Error("review task id is required");
  }
  return cleaned;
}

export function taskJournalPath(workspaceDir: string, sessionId: string): string {
  return path.join(reviewSessionDir(workspaceDir, sessionId), "journal.ndjson");
}

/**
 * Monotonic thread revision for UI poll. Counts non-empty journal lines so
 * CLI agent replies advance the probe without a server-side bump.
 */
export function reviewThreadRevision(workspaceDir: string, sessionId: string): number {
  try {
    const raw = fs.readFileSync(taskJournalPath(workspaceDir, sessionId), "utf8");
    let n = 0;
    for (const line of raw.split(/\r?\n/)) {
      if (line.trim()) {
        n += 1;
      }
    }
    return n;
  } catch {
    return 0;
  }
}
