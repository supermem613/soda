import { StructuredResult } from "../domain/StructuredResult.js";
import type { JsonObject } from "../domain/json.js";
import { isRuntimeString } from "../domain/runtime-type.js";
import type { SdGlobalOpts } from "../domain/types.js";
import { SodaError } from "../errors.js";
import type { SdContext } from "../context.js";
import {
  mapReviewToolArgs,
  runReviewMcpStdio,
  type ReviewMcpRunResult,
} from "../review/mcp.js";
import { runReadCommand, runTextReadCommand } from "../runtime.js";
import {
  listReviewSessions,
  readReviewSession,
  readReviewSessionStructure,
  type ReviewSessionSnapshot,
} from "../review/sessionStore.js";
import { filterReviewStructureFiles } from "../review/sessionStructure.js";
import { requestReviewNavigate } from "../review/navigate.js";
import {
  ReviewTaskConflictError,
  ReviewTaskNotFoundError,
  ReviewTaskStateError,
  abandonReviewTask,
  claimReviewTask,
  listReviewTasks,
  normalizeReviewTaskAnchor,
  postReviewTask,
  releaseReviewTask,
  replyReviewTask,
  resolveReviewTask,
  type PostReviewTaskInput,
  type ReviewTaskState,
} from "../review/taskJournal.js";

export interface ReviewCommandOptions {
  file?: string;
  patch?: boolean;
  session?: string;
  state?: string;
  message?: string;
  ifMatch?: string;
  actor?: string;
  line?: string;
  hunk?: string;
}

const READ_VERBS = new Set(["list", "show", "inbox"]);
const WRITE_VERBS = new Set([
  "note",
  "navigate",
  "claim",
  "release",
  "reply",
  "resolve",
  "abandon",
]);

/**
 * Agent control plane for live UI-scoped review sessions.
 * JSON envelope command is always `review` (no --json flag).
 */
export function registerReview(globals: SdGlobalOpts) {
  return async (
    op: string | undefined,
    target: string | undefined,
    options: ReviewCommandOptions = {},
  ) => {
    const verb = (op ?? "list").trim().toLowerCase();
    if (verb === "mcp") {
      return runTextReadCommand("review", globals, async (ctx) => {
        await runReviewMcpStdio({
          stdin: process.stdin,
          stdout: process.stdout,
          runReview: async (toolVerb, toolTarget, args) => {
            const mapped = mapReviewToolArgs(args);
            const result = await executeReview(ctx, toolVerb, toolTarget, toolArgsToOptions(mapped));
            return /* SAFETY: executeReview data is emitted through the JSON formatter. */ result.data as ReviewMcpRunResult;
          },
        });
        return undefined;
      });
    }
    return runReadCommand("review", globals, async (ctx) => executeReview(ctx, verb, target, options));
  };
}

async function executeReview(
  ctx: SdContext,
  verb: string,
  target: string | undefined,
  options: ReviewCommandOptions,
): Promise<StructuredResult> {
  if (!READ_VERBS.has(verb) && !WRITE_VERBS.has(verb)) {
    throw new SodaError({
      sdMessage: `soda: unknown 'sd review' subcommand '${verb}'.`,
      hint: "Use: sd review list | show | inbox | note | navigate | claim | release | reply | resolve | abandon | mcp",
    });
  }

  if (verb === "list") {
    const sessions = listReviewSessions({ workspaceDir: ctx.workspaceDir }).map(toListEntry);
    return new StructuredResult("review", sessions);
  }

  if (verb === "show") {
    const targetId = resolveSessionId(ctx.workspaceDir, options.session ?? target);
    const session = requireSession(ctx.workspaceDir, targetId);
    const structure = readReviewSessionStructure(ctx.workspaceDir, targetId);
    const files = structure
      ? filterReviewStructureFiles(structure, options.file)
      : [];
    return new StructuredResult("review", {
      sessionId: session.sessionId,
      surface: session.manifest.surface,
      status: session.manifest.status,
      alive: session.alive,
      openTaskCount: session.manifest.openTaskCount,
      rev: session.manifest.rev,
      createdAt: session.manifest.createdAt,
      updatedAt: session.manifest.updatedAt,
      runtime: session.runtime
        ? {
          kind: session.runtime.kind,
          pid: session.runtime.pid,
          url: session.runtime.url ?? null,
          heartbeatAt: session.runtime.heartbeatAt,
        }
        : null,
      structure: structure
        ? {
          schemaVersion: structure.schemaVersion,
          generatedAt: structure.generatedAt,
          fileCount: structure.files.length,
          files,
        }
        : null,
      // Patch bodies are opt-in later; -p currently only signals intent.
      patch: options.patch ? { included: false, reason: "patch projection not available yet" } : undefined,
    });
  }

  if (verb === "inbox") {
    const targetId = resolveSessionId(ctx.workspaceDir, options.session ?? target);
    const session = requireSession(ctx.workspaceDir, targetId);
    const state = parseStateFilter(options.state);
    const tasks = listReviewTasks({
      workspaceDir: ctx.workspaceDir,
      sessionId: targetId,
      state,
    }).map(toTaskEntry);
    return new StructuredResult("review", {
      sessionId: session.sessionId,
      rev: session.manifest.rev,
      openTaskCount: session.manifest.openTaskCount,
      tasks,
    });
  }

  if (verb === "note") {
    const body = options.message?.trim() || "";
    if (!body) {
      throw new SodaError({
        sdMessage: "soda: review note requires -m <text>.",
        hint: "Use: sd review note [session] -m <text> [-f <file>] [-l <line>] [-k <hunkId>] or sd review note <thread> -s <session> -m <text>",
      });
    }
    try {
      const { sessionId, threadId } = resolveNoteTarget(
        ctx.workspaceDir,
        options.session,
        target,
      );
      requireSession(ctx.workspaceDir, sessionId);
      const anchor = normalizeReviewTaskAnchor({
        file: options.file,
        line: options.line,
        hunkId: options.hunk,
      });
      const taskInput: PostReviewTaskInput = {
        workspaceDir: ctx.workspaceDir,
        sessionId,
        body,
        actor: options.actor?.trim() || "human",
      };
      if (threadId) {
        taskInput.taskId = threadId;
      }
      if (anchor) {
        taskInput.anchor = anchor;
      }
      const task = postReviewTask(taskInput);
      const session = requireSession(ctx.workspaceDir, sessionId);
      return new StructuredResult("review", {
        op: "note",
        sessionId,
        rev: session.manifest.rev,
        openTaskCount: session.manifest.openTaskCount,
        task: toTaskEntry(task),
      });
    } catch (error) {
      throw mapTaskError(error);
    }
  }

  if (verb === "navigate") {
    const sessionId = resolveSessionId(ctx.workspaceDir, options.session ?? target);
    requireSession(ctx.workspaceDir, sessionId);
    const file = options.file?.trim() || "";
    if (!file) {
      throw new SodaError({
        sdMessage: "soda: review navigate requires -f <file>.",
        hint: "Use: sd review navigate [session] -f <file> [-l <line>] [-k <hunkId>]",
      });
    }
    try {
      const result = await requestReviewNavigate({
        workspaceDir: ctx.workspaceDir,
        sessionId,
        file,
        line: options.line,
        hunkId: options.hunk,
        actor: options.actor?.trim() || "agent",
      });
      if (result.status === "failed") {
        throw new SodaError({
          sdMessage: `soda: ${result.reason ?? "review navigate failed"}.`,
          hint: "Use: sd review navigate [session] -f <file> [-l <line>] [-k <hunkId>]",
        });
      }
      return new StructuredResult("review", {
        op: "navigate",
        status: result.status,
        capability: result.capability,
        sessionId: result.sessionId,
        alive: result.alive,
        commandId: result.commandId,
        target: result.target,
        reason: result.reason,
        notifiedWorker: result.notifiedWorker,
        rev: result.rev,
      });
    } catch (error) {
      if (error instanceof SodaError) {
        throw error;
      }
      throw mapTaskError(error);
    }
  }

  const sessionId = resolveSessionId(ctx.workspaceDir, options.session);
  requireSession(ctx.workspaceDir, sessionId);
  const ifMatchRev = parseIfMatch(options.ifMatch);
  const actor = options.actor?.trim() || undefined;
  const taskId = target?.trim() || undefined;

  try {
    if (verb === "claim") {
      const task = claimReviewTask({
        workspaceDir: ctx.workspaceDir,
        sessionId,
        taskId,
        actor,
        ifMatchRev,
      });
      const session = requireSession(ctx.workspaceDir, sessionId);
      return new StructuredResult("review", {
        op: "claim",
        sessionId,
        rev: session.manifest.rev,
        openTaskCount: session.manifest.openTaskCount,
        task: toTaskEntry(task),
      });
    }

    if (!taskId) {
      throw new SodaError({
        sdMessage: `soda: 'sd review ${verb}' requires a thread id.`,
        hint: "Use: sd review claim [thread] | release <thread> -m <reason> | reply <thread> -m <text> | resolve <thread> | abandon <thread>",
      });
    }

    if (verb === "release") {
      const task = releaseReviewTask({
        workspaceDir: ctx.workspaceDir,
        sessionId,
        taskId,
        actor,
        reason: options.message,
        message: options.message,
        ifMatchRev,
      });
      const session = requireSession(ctx.workspaceDir, sessionId);
      return new StructuredResult("review", {
        op: "release",
        sessionId,
        rev: session.manifest.rev,
        openTaskCount: session.manifest.openTaskCount,
        task: toTaskEntry(task),
      });
    }

    if (verb === "reply") {
      const task = replyReviewTask({
        workspaceDir: ctx.workspaceDir,
        sessionId,
        taskId,
        actor,
        message: options.message,
        ifMatchRev,
      });
      const session = requireSession(ctx.workspaceDir, sessionId);
      return new StructuredResult("review", {
        op: "reply",
        sessionId,
        rev: session.manifest.rev,
        openTaskCount: session.manifest.openTaskCount,
        task: toTaskEntry(task),
      });
    }

    if (verb === "abandon") {
      const task = abandonReviewTask({
        workspaceDir: ctx.workspaceDir,
        sessionId,
        taskId,
        actor,
        message: options.message,
        reason: options.message,
        ifMatchRev,
      });
      const session = requireSession(ctx.workspaceDir, sessionId);
      return new StructuredResult("review", {
        op: "abandon",
        sessionId,
        rev: session.manifest.rev,
        openTaskCount: session.manifest.openTaskCount,
        task: toTaskEntry(task),
      });
    }

    const task = resolveReviewTask({
      workspaceDir: ctx.workspaceDir,
      sessionId,
      taskId,
      actor,
      message: options.message,
      ifMatchRev,
    });
    const session = requireSession(ctx.workspaceDir, sessionId);
    return new StructuredResult("review", {
      op: "resolve",
      sessionId,
      rev: session.manifest.rev,
      openTaskCount: session.manifest.openTaskCount,
      task: toTaskEntry(task),
    });
  } catch (error) {
    throw mapTaskError(error);
  }
}

function toolArgsToOptions(args: JsonObject): ReviewCommandOptions {
  return {
    file: optionalString(args.file),
    patch: args.patch === true,
    session: optionalString(args.session),
    state: optionalString(args.state),
    message: optionalString(args.message),
    ifMatch: optionalString(args.ifMatch),
    actor: optionalString(args.actor),
    line: args.line === undefined ? undefined : String(args.line),
    hunk: optionalString(args.hunk),
  };
}

function optionalString<TUnparsed>(value: TUnparsed): string | undefined {
  return isRuntimeString(value) && value.trim() ? value : undefined;
}

function mapTaskError<TUnparsed>(error: TUnparsed): SodaError | TUnparsed {
  if (error instanceof ReviewTaskConflictError) {
    return new SodaError({
      sdMessage: `soda: ${error.message}`,
      hint: "Re-run `sd review show` or `sd review inbox` and pass the current rev with -r.",
    });
  }
  if (error instanceof ReviewTaskNotFoundError) {
    return new SodaError({
      sdMessage: `soda: ${error.message}`,
      hint: "Run `sd review inbox` to list open tasks.",
    });
  }
  if (error instanceof ReviewTaskStateError) {
    return new SodaError({
      sdMessage: `soda: ${error.message}`,
      hint: "Run `sd review inbox -t waiting`, claim the thread, then reply; use note on the thread id to continue the human side.",
    });
  }
  if (error instanceof Error && /requires -m /.test(error.message)) {
    return new SodaError({
      sdMessage: `soda: ${error.message}`,
      hint: "Pass -m with the required text.",
    });
  }
  if (error instanceof Error && /review note /.test(error.message)) {
    return new SodaError({
      sdMessage: `soda: ${error.message}`,
      hint: "Use: sd review note [session] -m <text> [-f <file>] [-l <line>] [-k <hunkId>]",
    });
  }
  if (error instanceof Error && error.message.startsWith("review session not found:")) {
    return new SodaError({
      sdMessage: `soda: ${error.message}`,
      hint: "Run `sd review list` to see live review sessions.",
    });
  }
  return error;
}

function parseIfMatch(value: string | undefined): number | undefined {
  if (value === undefined || value.trim() === "") {
    return undefined;
  }
  const rev = Number(value);
  if (!Number.isInteger(rev) || rev < 0) {
    throw new SodaError({
      sdMessage: `soda: invalid -r rev '${value}'.`,
      hint: "Pass a non-negative integer session rev from `sd review show` or `sd review inbox`.",
    });
  }
  return rev;
}

function parseStateFilter(value: string | undefined): ReviewTaskState | ReviewTaskState[] | undefined {
  if (!value || !value.trim()) {
    return undefined;
  }
  const parts = value.split(",").map((part) => part.trim().toLowerCase()).filter(Boolean);
  const states: ReviewTaskState[] = [];
  for (const part of parts) {
    if (!isReviewTaskState(part)) {
      throw new SodaError({
        sdMessage: `soda: invalid inbox state '${part}'.`,
        hint: "Use active, resolved, abandoned, waiting, claimed, idle, replied (comma-separated).",
      });
    }
    states.push(part);
  }

  function isReviewTaskState(value: string): value is ReviewTaskState {
    return value === "active"
      || value === "resolved"
      || value === "abandoned"
      || value === "waiting"
      || value === "claimed"
      || value === "idle"
      || value === "replied";
  }
  return states.length === 1 ? states[0] : states;
}

/**
 * note target rules:
 * - `-s session` + optional thread target → create or append on that session
 * - bare session id → create on that session
 * - bare thread id (not a session) → append/create-id on the sole session
 */
type ReviewNoteTarget = { sessionId: string; threadId?: string };

function resolveNoteTarget(
  workspaceDir: string,
  sessionOpt: string | undefined,
  target: string | undefined,
): ReviewNoteTarget {
  const explicitSession = sessionOpt?.trim() || undefined;
  const token = target?.trim() || undefined;
  if (explicitSession) {
    const result: ReviewNoteTarget = {
      sessionId: resolveSessionId(workspaceDir, explicitSession),
    };
    if (token) {
      result.threadId = token;
    }
    return result;
  }
  if (token) {
    if (readReviewSession(workspaceDir, token)) {
      return { sessionId: token };
    }
    return {
      sessionId: resolveSessionId(workspaceDir, undefined),
      threadId: token,
    };
  }
  return { sessionId: resolveSessionId(workspaceDir, undefined) };
}

function resolveSessionId(workspaceDir: string, explicit: string | undefined): string {
  const trimmed = explicit?.trim();
  if (trimmed) {
    return trimmed;
  }
  const picked = pickDefaultSessionId(workspaceDir);
  if (!picked) {
    const sessions = listReviewSessions({ workspaceDir });
    if (sessions.length === 0) {
      throw new SodaError({
        sdMessage: "soda: no review session found.",
        hint: "Start a review with `sd vdiff` or `sd tdiff`, then run `sd review list`.",
      });
    }
    throw new SodaError({
      sdMessage: "soda: multiple review sessions exist; pass a session id.",
      hint: `Candidates: ${sessions.map((session) => session.sessionId).join(", ")}. Use -s <id> for task verbs.`,
    });
  }
  return picked;
}

function requireSession(workspaceDir: string, sessionId: string): ReviewSessionSnapshot {
  const session = readReviewSession(workspaceDir, sessionId);
  if (!session) {
    throw new SodaError({
      sdMessage: `soda: review session not found: ${sessionId}`,
      hint: "Run `sd review list` to see live review sessions.",
    });
  }
  return session;
}

function pickDefaultSessionId(workspaceDir: string): string | undefined {
  const sessions = listReviewSessions({ workspaceDir });
  const running = sessions.filter((session) => session.manifest.status === "running" && session.alive);
  if (running.length === 1) {
    return running[0]?.sessionId;
  }
  if (sessions.length === 1) {
    return sessions[0]?.sessionId;
  }
  return undefined;
}

function toListEntry(session: ReviewSessionSnapshot) {
  return {
    sessionId: session.sessionId,
    surface: session.manifest.surface,
    status: session.manifest.status,
    alive: session.alive,
    openTaskCount: session.manifest.openTaskCount,
    rev: session.manifest.rev,
    updatedAt: session.manifest.updatedAt,
    runtimeKind: session.runtime?.kind ?? null,
    pid: session.runtime?.pid ?? null,
    url: session.runtime?.url ?? null,
  };
}

function toTaskEntry(task: {
  taskId: string;
  threadId: string;
  status: "active" | "resolved" | "abandoned";
  state: ReviewTaskState;
  queue: "waiting" | "claimed" | "idle";
  needsAgent: boolean;
  messages: Array<{
    messageId: string;
    ts: string;
    role: "human" | "agent";
    actor: string;
    body: string;
  }>;
  body: string;
  createdAt: string;
  updatedAt: string;
  anchor?: { file?: string; line?: number; hunkId?: string };
  actor?: string;
  claimedBy?: string;
  claimedAt?: string;
  lastMessage?: string;
  lastRole?: "human" | "agent";
  lastReason?: string;
}) {
  return {
    taskId: task.taskId,
    threadId: task.threadId,
    status: task.status,
    state: task.state,
    queue: task.queue,
    needsAgent: task.needsAgent,
    messages: task.messages,
    body: task.body,
    createdAt: task.createdAt,
    updatedAt: task.updatedAt,
    anchor: task.anchor ?? null,
    actor: task.actor ?? null,
    claimedBy: task.claimedBy ?? null,
    claimedAt: task.claimedAt ?? null,
    lastMessage: task.lastMessage ?? null,
    lastRole: task.lastRole ?? null,
    lastReason: task.lastReason ?? null,
  };
}
