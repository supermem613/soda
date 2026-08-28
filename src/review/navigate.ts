/**
 * Capability-negotiated review navigation for live UI surfaces.
 *
 * WHY: agents need to point the open review window at a file/line/hunk without
 * owning browser selection state. The CLI must not hang waiting for UI apply.
 *
 * INVARIANT: navigate is accepted only when a live runtime advertises the
 * "navigate" capability. Pending commands live under runtime/command.json and
 * are best-effort delivered over the worker HTTP channel when a URL exists.
 * Diff or structure drift never auto-applies a stale command.
 */

import path from "node:path";

import {
  isObjectOrNull,
  isRuntimeNumber,
  isRuntimeString,
} from "../domain/runtime-type.js";
import { atomicWriteFileSync } from "../platform/atomicWrite.js";
import { fs } from "../platform/hostFs.js";
import {
  readReviewSession,
  readReviewSessionStructure,
  reviewSessionDir,
  type ReviewSessionRuntime,
} from "./sessionStore.js";
import { normalizeReviewTaskAnchor, type ReviewTaskAnchor } from "./taskJournal.js";

export const REVIEW_NAV_SCHEMA_VERSION = 1 as const;
export const REVIEW_NAVIGATE_CAPABILITY = "navigate" as const;

export type ReviewNavigateStatus = "pending" | "accepted" | "applied" | "failed" | "unavailable";

export interface ReviewNavigateCommand {
  schemaVersion: typeof REVIEW_NAV_SCHEMA_VERSION;
  type: "navigate";
  id: string;
  ts: string;
  status: ReviewNavigateStatus;
  target: ReviewTaskAnchor & { file: string };
  actor?: string;
  reason?: string;
  error?: string;
}

type ReviewNavigateJournalEventType = "nav.requested" | "nav.applied" | "nav.failed";

interface ReviewNavigateJournalEvent {
  schemaVersion: typeof REVIEW_NAV_SCHEMA_VERSION;
  type: ReviewNavigateJournalEventType;
  ts: string;
  commandId: string;
  target: ReviewTaskAnchor & { file: string };
  actor?: string;
  error?: string;
}

export interface RequestReviewNavigateInput {
  workspaceDir: string;
  sessionId: string;
  file: string;
  line?: string | number;
  hunkId?: string;
  actor?: string;
  now?: () => Date;
  /** Optional HTTP notifier used by tests; production uses runtime.url. */
  notifyWorker?: (url: string, command: ReviewNavigateCommand) => Promise<boolean>;
  isProcessAlive?: (pid: number) => boolean;
}

export interface RequestReviewNavigateResult {
  status: "accepted" | "unavailable" | "failed";
  capability: boolean;
  sessionId: string;
  alive: boolean;
  commandId: string | null;
  target: (ReviewTaskAnchor & { file: string }) | null;
  reason: string | null;
  notifiedWorker: boolean;
  rev: number;
}

export function runtimeHasNavigateCapability(runtime: ReviewSessionRuntime | null | undefined): boolean {
  if (!runtime) {
    return false;
  }
  const caps = runtime.capabilities ?? [];
  return caps.includes(REVIEW_NAVIGATE_CAPABILITY);
}

/** Pending/accepted commands the live UI may still apply. */
export function readPendingReviewNavigate(
  workspaceDir: string,
  sessionId: string,
): ReviewNavigateCommand | null {
  const command = readReviewNavigateCommand(workspaceDir, sessionId);
  if (!command) {
    return null;
  }
  if (command.status === "pending" || command.status === "accepted") {
    return command;
  }
  return null;
}

export function readReviewNavigateCommand(
  workspaceDir: string,
  sessionId: string,
): ReviewNavigateCommand | null {
  const filePath = commandPath(reviewSessionDir(workspaceDir, sessionId));
  if (!fs.existsSync(filePath)) {
    return null;
  }
  try {
    const raw = /* SAFETY: asserted as Partial<ReviewNavigateCommand>. */ JSON.parse(fs.readFileSync(filePath, "utf8")) as Partial<ReviewNavigateCommand>;
    if (raw.schemaVersion !== REVIEW_NAV_SCHEMA_VERSION || raw.type !== "navigate") {
      return null;
    }
    if (!isRuntimeString(raw.id) || !raw.id) {
      return null;
    }
    if (
      !isObjectOrNull(raw.target)
      || raw.target === null
      || !isRuntimeString(raw.target.file)
      || !raw.target.file.trim()
    ) {
      return null;
    }
    const target: ReviewTaskAnchor & { file: string } = {
      file: raw.target.file.trim(),
    };
    if (isRuntimeNumber(raw.target.line)) {
      target.line = raw.target.line;
    }
    if (isRuntimeString(raw.target.hunkId) && raw.target.hunkId) {
      target.hunkId = raw.target.hunkId;
    }
    const command: ReviewNavigateCommand = {
      schemaVersion: REVIEW_NAV_SCHEMA_VERSION,
      type: "navigate",
      id: raw.id,
      ts: String(raw.ts ?? ""),
      status: raw.status || "pending",
      target,
    };
    if (isRuntimeString(raw.actor)) {
      command.actor = raw.actor;
    }
    if (isRuntimeString(raw.reason)) {
      command.reason = raw.reason;
    }
    if (isRuntimeString(raw.error)) {
      command.error = raw.error;
    }
    return command;
  } catch {
    return null;
  }
}

export function ackReviewNavigateCommand(input: {
  workspaceDir: string;
  sessionId: string;
  commandId: string;
  status: "applied" | "failed";
  error?: string;
  now?: () => Date;
}): ReviewNavigateCommand | null {
  const current = readReviewNavigateCommand(input.workspaceDir, input.sessionId);
  if (!current || current.id !== input.commandId) {
    return null;
  }
  const now = (input.now ?? (() => new Date()))().toISOString();
  const next: ReviewNavigateCommand = {
    ...current,
    status: input.status,
    ts: now,
  };
  if (input.error) {
    next.error = input.error;
  }
  writeCommand(reviewSessionDir(input.workspaceDir, input.sessionId), next);
  const event: ReviewNavigateJournalEvent = {
    schemaVersion: REVIEW_NAV_SCHEMA_VERSION,
    type: input.status === "applied" ? "nav.applied" : "nav.failed",
    ts: now,
    commandId: current.id,
    target: current.target,
  };
  if (input.error) {
    event.error = input.error;
  }
  appendNavJournal(reviewSessionDir(input.workspaceDir, input.sessionId), event);
  return next;
}

export async function requestReviewNavigate(
  input: RequestReviewNavigateInput,
): Promise<RequestReviewNavigateResult> {
  const session = readReviewSession(
    input.workspaceDir,
    input.sessionId,
    input.isProcessAlive,
  );
  if (!session) {
    return unavailable(input.sessionId, false, false, "review session not found", 0);
  }

  const file = input.file?.trim() || "";
  if (!file) {
    return {
      status: "failed",
      capability: runtimeHasNavigateCapability(session.runtime),
      sessionId: session.sessionId,
      alive: session.alive,
      commandId: null,
      target: null,
      reason: "review navigate requires -f <file>",
      notifiedWorker: false,
      rev: session.manifest.rev,
    };
  }

  let target: ReviewTaskAnchor & { file: string };
  try {
    const anchor = normalizeReviewTaskAnchor({
      file,
      line: input.line,
      hunkId: input.hunkId,
    });
    target = {
      file,
    };
    if (anchor?.line !== undefined) {
      target.line = anchor.line;
    }
    if (anchor?.hunkId) {
      target.hunkId = anchor.hunkId;
    }
  } catch (error) {
    return {
      status: "failed",
      capability: runtimeHasNavigateCapability(session.runtime),
      sessionId: session.sessionId,
      alive: session.alive,
      commandId: null,
      target: null,
      reason: error instanceof Error ? error.message : String(error),
      notifiedWorker: false,
      rev: session.manifest.rev,
    };
  }

  if (!session.alive || !session.runtime) {
    return unavailable(
      session.sessionId,
      false,
      false,
      "review session is not live",
      session.manifest.rev,
      target,
    );
  }

  const capability = runtimeHasNavigateCapability(session.runtime);
  if (!capability) {
    return unavailable(
      session.sessionId,
      true,
      false,
      "live surface does not advertise navigate",
      session.manifest.rev,
      target,
    );
  }

  const structure = readReviewSessionStructure(input.workspaceDir, session.sessionId);
  if (structure && structure.files.length > 0) {
    const known = structure.files.some((entry) => entry.path === target.file);
    if (!known) {
      return {
        status: "failed",
        capability: true,
        sessionId: session.sessionId,
        alive: true,
        commandId: null,
        target,
        reason: `file not in review structure: ${target.file}`,
        notifiedWorker: false,
        rev: session.manifest.rev,
      };
    }
  }

  const now = (input.now ?? (() => new Date()))().toISOString();
  const command: ReviewNavigateCommand = {
    schemaVersion: REVIEW_NAV_SCHEMA_VERSION,
    type: "navigate",
    id: `nav-${Date.now().toString(36)}`,
    ts: now,
    status: "pending",
    target,
    actor: input.actor?.trim() || "agent",
  };
  writeCommand(session.dir, command);
  const event: ReviewNavigateJournalEvent = {
    schemaVersion: REVIEW_NAV_SCHEMA_VERSION,
    type: "nav.requested",
    ts: now,
    commandId: command.id,
    target,
    actor: command.actor,
  };
  appendNavJournal(session.dir, event);

  let notifiedWorker = false;
  if (session.runtime.url) {
    const notify = input.notifyWorker ?? defaultNotifyWorker;
    notifiedWorker = await notify(session.runtime.url, command);
  }

  // Accepted means durable pending command is recorded. UI apply is async.
  const accepted: ReviewNavigateCommand = { ...command, status: "accepted" };
  writeCommand(session.dir, accepted);

  return {
    status: "accepted",
    capability: true,
    sessionId: session.sessionId,
    alive: true,
    commandId: command.id,
    target,
    reason: null,
    notifiedWorker,
    rev: session.manifest.rev,
  };
}

function unavailable(
  sessionId: string,
  alive: boolean,
  capability: boolean,
  reason: string,
  rev: number,
  target: (ReviewTaskAnchor & { file: string }) | null = null,
): RequestReviewNavigateResult {
  return {
    status: "unavailable",
    capability,
    sessionId,
    alive,
    commandId: null,
    target,
    reason,
    notifiedWorker: false,
    rev,
  };
}

function commandPath(sessionDir: string): string {
  return path.join(sessionDir, "runtime", "command.json");
}

function writeCommand(sessionDir: string, command: ReviewNavigateCommand): void {
  fs.mkdirSync(path.join(sessionDir, "runtime"), { recursive: true });
  atomicWriteFileSync(commandPath(sessionDir), `${JSON.stringify(command)}\n`);
}

function appendNavJournal(
  sessionDir: string,
  event: ReviewNavigateJournalEvent,
): void {
  const journalPath = path.join(sessionDir, "journal.ndjson");
  fs.mkdirSync(sessionDir, { recursive: true });
  fs.appendFileSync(journalPath, `${JSON.stringify(event)}\n`, "utf8");
}

async function defaultNotifyWorker(url: string, command: ReviewNavigateCommand): Promise<boolean> {
  try {
    const endpoint = new URL(url);
    endpoint.pathname = "/navigate";
    const res = await fetch(endpoint, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(command),
      signal: AbortSignal.timeout(750),
    });
    return res.ok;
  } catch {
    return false;
  }
}
