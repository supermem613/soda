import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  ReviewTaskConflictError,
  ReviewTaskNotFoundError,
  ReviewTaskStateError,
  abandonReviewTask,
  claimReviewTask,
  filterReviewStructureFiles,
  listReviewTasks,
  normalizeReviewTaskAnchor,
  postReviewTask,
  releaseReviewTask,
  replyReviewTask,
  requestReviewNavigate,
  resolveReviewTask
} from "./chunk-C2G2QTAW.js";
import {
  listReviewSessions,
  readReviewSession,
  readReviewSessionStructure
} from "./chunk-VM3VG2GU.js";
import {
  moduleDir,
  readSodaVersion
} from "./chunk-WRK4INEN.js";
import {
  runReadCommand,
  runTextReadCommand
} from "./chunk-IPXSZ7BA.js";
import "./chunk-EV4QPXXP.js";
import "./chunk-25AFDZPO.js";
import "./chunk-3MS64B5W.js";
import "./chunk-5OFI3CXK.js";
import {
  SodaError
} from "./chunk-4KH43DDD.js";
import "./chunk-AMUQ37X2.js";
import "./chunk-3HOS3ZNI.js";
import {
  StructuredResult
} from "./chunk-RV4J47W2.js";
import {
  isObjectOrNull,
  isRuntimeString
} from "./chunk-2XO6535U.js";
import "./chunk-T22NTAT5.js";
import "./chunk-HXGHUAAV.js";

// src/review/mcp.ts
var SERVER_VERSION = readSodaVersion(moduleDir(import.meta.url));
var REVIEW_TOOL_INPUT_SCHEMA = {
  type: "object",
  properties: {
    session: { type: "string", description: "Review session id." },
    thread: { type: "string", description: "Thread or task id." },
    state: { type: "string", description: "Inbox filter such as waiting or claimed." },
    message: { type: "string", description: "Note, reply, or reason text." },
    file: { type: "string", description: "Anchor or navigate file path." },
    line: { type: "string", description: "1-based line number." },
    hunk: { type: "string", description: "Hunk id." },
    actor: { type: "string", description: "Actor label." }
  }
};
var REVIEW_TOOLS = [
  { name: "review_list", description: "List live review sessions.", inputSchema: REVIEW_TOOL_INPUT_SCHEMA },
  { name: "review_inbox", description: "List review threads, optionally filtered by queue state.", inputSchema: REVIEW_TOOL_INPUT_SCHEMA },
  { name: "review_show", description: "Show a live review session or one file projection.", inputSchema: REVIEW_TOOL_INPUT_SCHEMA },
  { name: "review_claim", description: "Claim a waiting review thread.", inputSchema: REVIEW_TOOL_INPUT_SCHEMA },
  { name: "review_reply", description: "Append an agent reply on a claimed thread.", inputSchema: REVIEW_TOOL_INPUT_SCHEMA },
  { name: "review_resolve", description: "Resolve a claimed review thread.", inputSchema: REVIEW_TOOL_INPUT_SCHEMA },
  { name: "review_note", description: "Create or append a human note thread.", inputSchema: REVIEW_TOOL_INPUT_SCHEMA },
  { name: "review_navigate", description: "Ask the live UI to jump to a file or line.", inputSchema: REVIEW_TOOL_INPUT_SCHEMA },
  { name: "review_release", description: "Release a claimed thread back to the queue.", inputSchema: REVIEW_TOOL_INPUT_SCHEMA },
  { name: "review_abandon", description: "Abandon a review thread.", inputSchema: REVIEW_TOOL_INPUT_SCHEMA }
];
var TOOL_VERBS = new Map(REVIEW_TOOLS.map((tool) => [tool.name, tool.name.slice("review_".length)]));
async function handleReviewMcpMessage(request, deps = {}) {
  const id = request.id ?? null;
  if (request.method === "initialize") {
    return {
      jsonrpc: "2.0",
      id,
      result: {
        protocolVersion: "2024-11-05",
        capabilities: { tools: {} },
        // Copilot rmcp requires Implementation.version. Without it, initialize
        // deserializes as CustomResult and the client disconnects.
        serverInfo: { name: "sd-review", version: SERVER_VERSION }
      }
    };
  }
  if (request.method === "tools/list") {
    return { jsonrpc: "2.0", id, result: { tools: REVIEW_TOOLS } };
  }
  if (request.method === "tools/call") {
    return callReviewTool(id, request.params, deps.runReview);
  }
  if (request.method === "ping") {
    return { jsonrpc: "2.0", id, result: {} };
  }
  return {
    jsonrpc: "2.0",
    id,
    error: { code: -32601, message: `Method not found: ${String(request.method ?? "")}` }
  };
}
async function callReviewTool(id, params, runReview) {
  const body = isObjectOrNull(params) && params !== null && !Array.isArray(params) ? (
    /* SAFETY: asserted as ReviewMcpCallParamsContract after object and array checks. */
    params
  ) : {};
  const name = isRuntimeString(body.name) ? body.name : "";
  const verb = TOOL_VERBS.get(name);
  if (!verb) {
    return { jsonrpc: "2.0", id, error: { code: -32602, message: `Unknown tool: ${name}` } };
  }
  if (!runReview) {
    return { jsonrpc: "2.0", id, error: { code: -32603, message: "Review runner is not configured." } };
  }
  const args = isObjectOrNull(body.arguments) && body.arguments !== null && !Array.isArray(body.arguments) ? (
    /* SAFETY: asserted as JsonObject after object and array checks. */
    body.arguments
  ) : {};
  const target = firstString(args.thread, args.session, args.sessionId);
  try {
    const result = await runReview(verb, target, mapReviewToolArgs(args));
    return {
      jsonrpc: "2.0",
      id,
      result: { content: [{ type: "text", text: JSON.stringify(result) }] }
    };
  } catch (err) {
    return {
      jsonrpc: "2.0",
      id,
      error: { code: -32e3, message: mcpErrorMessage(err) }
    };
  }
}
function firstString(...values) {
  for (const value of values) {
    if (isRuntimeString(value) && value.trim()) {
      return value;
    }
  }
  return void 0;
}
function mapReviewToolArgs(args) {
  const mapped = { ...args };
  if (isRuntimeString(args.body) && args.body.trim() && !isRuntimeString(args.message)) {
    mapped.message = args.body;
  }
  if (args.rev !== void 0 && args.ifMatch === void 0) {
    mapped.ifMatch = String(args.rev);
  }
  return mapped;
}
async function runReviewMcpStdio(options) {
  let pending = "";
  const { stdin, stdout, runReview } = options;
  async function consume() {
    while (true) {
      const taken = takeMcpFrame(pending);
      if (!taken) {
        return;
      }
      pending = taken.rest;
      let request;
      try {
        request = /* SAFETY: asserted as ReviewMcpRequest after JSON parsing the MCP frame. */
        JSON.parse(taken.body);
      } catch {
        writeMcpFrame(stdout, {
          jsonrpc: "2.0",
          id: null,
          error: { code: -32700, message: "Parse error" }
        });
        continue;
      }
      if (isRuntimeString(request.method) && request.method.startsWith("notifications/")) {
        continue;
      }
      const response = await handleReviewMcpMessage(request, { runReview });
      writeMcpFrame(stdout, response);
    }
  }
  await new Promise((resolve, reject) => {
    stdin.on("data", (chunk) => {
      pending += Buffer.from(chunk).toString("utf8");
      void consume().catch(reject);
    });
    stdin.on("end", () => {
      void consume().then(resolve, reject);
    });
    stdin.on("error", reject);
  });
}
function takeMcpFrame(buffer) {
  if (!buffer) {
    return null;
  }
  if (buffer.startsWith("{")) {
    const newline = buffer.indexOf("\n");
    if (newline < 0) {
      return null;
    }
    return { body: buffer.slice(0, newline).trim(), rest: buffer.slice(newline + 1) };
  }
  const headerEnd = buffer.indexOf("\r\n\r\n");
  if (headerEnd < 0) {
    return null;
  }
  const match = buffer.slice(0, headerEnd).match(/Content-Length:\s*(\d+)/i);
  if (!match) {
    return takeMcpFrame(buffer.slice(headerEnd + 4));
  }
  const length = Number(match[1]);
  const start = headerEnd + 4;
  if (buffer.length < start + length) {
    return null;
  }
  return { body: buffer.slice(start, start + length), rest: buffer.slice(start + length) };
}
function writeMcpFrame(stdout, message) {
  stdout.write(`${JSON.stringify(message)}
`);
}
function mcpErrorMessage(err) {
  if (isObjectOrNull(err) && err !== null && "sdMessage" in err && isRuntimeString(err.sdMessage)) {
    return err.sdMessage;
  }
  return err instanceof Error ? err.message : String(err);
}

// src/commands/review.ts
var READ_VERBS = /* @__PURE__ */ new Set(["list", "show", "inbox"]);
var WRITE_VERBS = /* @__PURE__ */ new Set([
  "note",
  "navigate",
  "claim",
  "release",
  "reply",
  "resolve",
  "abandon"
]);
function registerReview(globals) {
  return async (op, target, options = {}) => {
    const verb = (op ?? "list").trim().toLowerCase();
    if (verb === "mcp") {
      return runTextReadCommand("review", globals, async (ctx) => {
        await runReviewMcpStdio({
          stdin: process.stdin,
          stdout: process.stdout,
          runReview: async (toolVerb, toolTarget, args) => {
            const mapped = mapReviewToolArgs(args);
            const result = await executeReview(ctx, toolVerb, toolTarget, toolArgsToOptions(mapped));
            return (
              /* SAFETY: executeReview data is emitted through the JSON formatter. */
              result.data
            );
          }
        });
        return void 0;
      });
    }
    return runReadCommand("review", globals, async (ctx) => executeReview(ctx, verb, target, options));
  };
}
async function executeReview(ctx, verb, target, options) {
  if (!READ_VERBS.has(verb) && !WRITE_VERBS.has(verb)) {
    throw new SodaError({
      sdMessage: `soda: unknown 'sd review' subcommand '${verb}'.`,
      hint: "Use: sd review list | show | inbox | note | navigate | claim | release | reply | resolve | abandon | mcp"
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
    const files = structure ? filterReviewStructureFiles(structure, options.file) : [];
    return new StructuredResult("review", {
      sessionId: session.sessionId,
      surface: session.manifest.surface,
      status: session.manifest.status,
      alive: session.alive,
      openTaskCount: session.manifest.openTaskCount,
      rev: session.manifest.rev,
      createdAt: session.manifest.createdAt,
      updatedAt: session.manifest.updatedAt,
      runtime: session.runtime ? {
        kind: session.runtime.kind,
        pid: session.runtime.pid,
        url: session.runtime.url ?? null,
        heartbeatAt: session.runtime.heartbeatAt
      } : null,
      structure: structure ? {
        schemaVersion: structure.schemaVersion,
        generatedAt: structure.generatedAt,
        fileCount: structure.files.length,
        files
      } : null,
      // Patch bodies are opt-in later; -p currently only signals intent.
      patch: options.patch ? { included: false, reason: "patch projection not available yet" } : void 0
    });
  }
  if (verb === "inbox") {
    const targetId = resolveSessionId(ctx.workspaceDir, options.session ?? target);
    const session = requireSession(ctx.workspaceDir, targetId);
    const state = parseStateFilter(options.state);
    const tasks = listReviewTasks({
      workspaceDir: ctx.workspaceDir,
      sessionId: targetId,
      state
    }).map(toTaskEntry);
    return new StructuredResult("review", {
      sessionId: session.sessionId,
      rev: session.manifest.rev,
      openTaskCount: session.manifest.openTaskCount,
      tasks
    });
  }
  if (verb === "note") {
    const body = options.message?.trim() || "";
    if (!body) {
      throw new SodaError({
        sdMessage: "soda: review note requires -m <text>.",
        hint: "Use: sd review note [session] -m <text> [-f <file>] [-l <line>] [-k <hunkId>] or sd review note <thread> -s <session> -m <text>"
      });
    }
    try {
      const { sessionId: sessionId2, threadId } = resolveNoteTarget(
        ctx.workspaceDir,
        options.session,
        target
      );
      requireSession(ctx.workspaceDir, sessionId2);
      const anchor = normalizeReviewTaskAnchor({
        file: options.file,
        line: options.line,
        hunkId: options.hunk
      });
      const taskInput = {
        workspaceDir: ctx.workspaceDir,
        sessionId: sessionId2,
        body,
        actor: options.actor?.trim() || "human"
      };
      if (threadId) {
        taskInput.taskId = threadId;
      }
      if (anchor) {
        taskInput.anchor = anchor;
      }
      const task = postReviewTask(taskInput);
      const session = requireSession(ctx.workspaceDir, sessionId2);
      return new StructuredResult("review", {
        op: "note",
        sessionId: sessionId2,
        rev: session.manifest.rev,
        openTaskCount: session.manifest.openTaskCount,
        task: toTaskEntry(task)
      });
    } catch (error) {
      throw mapTaskError(error);
    }
  }
  if (verb === "navigate") {
    const sessionId2 = resolveSessionId(ctx.workspaceDir, options.session ?? target);
    requireSession(ctx.workspaceDir, sessionId2);
    const file = options.file?.trim() || "";
    if (!file) {
      throw new SodaError({
        sdMessage: "soda: review navigate requires -f <file>.",
        hint: "Use: sd review navigate [session] -f <file> [-l <line>] [-k <hunkId>]"
      });
    }
    try {
      const result = await requestReviewNavigate({
        workspaceDir: ctx.workspaceDir,
        sessionId: sessionId2,
        file,
        line: options.line,
        hunkId: options.hunk,
        actor: options.actor?.trim() || "agent"
      });
      if (result.status === "failed") {
        throw new SodaError({
          sdMessage: `soda: ${result.reason ?? "review navigate failed"}.`,
          hint: "Use: sd review navigate [session] -f <file> [-l <line>] [-k <hunkId>]"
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
        rev: result.rev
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
  const actor = options.actor?.trim() || void 0;
  const taskId = target?.trim() || void 0;
  try {
    if (verb === "claim") {
      const task2 = claimReviewTask({
        workspaceDir: ctx.workspaceDir,
        sessionId,
        taskId,
        actor,
        ifMatchRev
      });
      const session2 = requireSession(ctx.workspaceDir, sessionId);
      return new StructuredResult("review", {
        op: "claim",
        sessionId,
        rev: session2.manifest.rev,
        openTaskCount: session2.manifest.openTaskCount,
        task: toTaskEntry(task2)
      });
    }
    if (!taskId) {
      throw new SodaError({
        sdMessage: `soda: 'sd review ${verb}' requires a thread id.`,
        hint: "Use: sd review claim [thread] | release <thread> -m <reason> | reply <thread> -m <text> | resolve <thread> | abandon <thread>"
      });
    }
    if (verb === "release") {
      const task2 = releaseReviewTask({
        workspaceDir: ctx.workspaceDir,
        sessionId,
        taskId,
        actor,
        reason: options.message,
        message: options.message,
        ifMatchRev
      });
      const session2 = requireSession(ctx.workspaceDir, sessionId);
      return new StructuredResult("review", {
        op: "release",
        sessionId,
        rev: session2.manifest.rev,
        openTaskCount: session2.manifest.openTaskCount,
        task: toTaskEntry(task2)
      });
    }
    if (verb === "reply") {
      const task2 = replyReviewTask({
        workspaceDir: ctx.workspaceDir,
        sessionId,
        taskId,
        actor,
        message: options.message,
        ifMatchRev
      });
      const session2 = requireSession(ctx.workspaceDir, sessionId);
      return new StructuredResult("review", {
        op: "reply",
        sessionId,
        rev: session2.manifest.rev,
        openTaskCount: session2.manifest.openTaskCount,
        task: toTaskEntry(task2)
      });
    }
    if (verb === "abandon") {
      const task2 = abandonReviewTask({
        workspaceDir: ctx.workspaceDir,
        sessionId,
        taskId,
        actor,
        message: options.message,
        reason: options.message,
        ifMatchRev
      });
      const session2 = requireSession(ctx.workspaceDir, sessionId);
      return new StructuredResult("review", {
        op: "abandon",
        sessionId,
        rev: session2.manifest.rev,
        openTaskCount: session2.manifest.openTaskCount,
        task: toTaskEntry(task2)
      });
    }
    const task = resolveReviewTask({
      workspaceDir: ctx.workspaceDir,
      sessionId,
      taskId,
      actor,
      message: options.message,
      ifMatchRev
    });
    const session = requireSession(ctx.workspaceDir, sessionId);
    return new StructuredResult("review", {
      op: "resolve",
      sessionId,
      rev: session.manifest.rev,
      openTaskCount: session.manifest.openTaskCount,
      task: toTaskEntry(task)
    });
  } catch (error) {
    throw mapTaskError(error);
  }
}
function toolArgsToOptions(args) {
  return {
    file: optionalString(args.file),
    patch: args.patch === true,
    session: optionalString(args.session),
    state: optionalString(args.state),
    message: optionalString(args.message),
    ifMatch: optionalString(args.ifMatch),
    actor: optionalString(args.actor),
    line: args.line === void 0 ? void 0 : String(args.line),
    hunk: optionalString(args.hunk)
  };
}
function optionalString(value) {
  return isRuntimeString(value) && value.trim() ? value : void 0;
}
function mapTaskError(error) {
  if (error instanceof ReviewTaskConflictError) {
    return new SodaError({
      sdMessage: `soda: ${error.message}`,
      hint: "Re-run `sd review show` or `sd review inbox` and pass the current rev with -r."
    });
  }
  if (error instanceof ReviewTaskNotFoundError) {
    return new SodaError({
      sdMessage: `soda: ${error.message}`,
      hint: "Run `sd review inbox` to list open tasks."
    });
  }
  if (error instanceof ReviewTaskStateError) {
    return new SodaError({
      sdMessage: `soda: ${error.message}`,
      hint: "Run `sd review inbox -t waiting`, claim the thread, then reply; use note on the thread id to continue the human side."
    });
  }
  if (error instanceof Error && /requires -m /.test(error.message)) {
    return new SodaError({
      sdMessage: `soda: ${error.message}`,
      hint: "Pass -m with the required text."
    });
  }
  if (error instanceof Error && /review note /.test(error.message)) {
    return new SodaError({
      sdMessage: `soda: ${error.message}`,
      hint: "Use: sd review note [session] -m <text> [-f <file>] [-l <line>] [-k <hunkId>]"
    });
  }
  if (error instanceof Error && error.message.startsWith("review session not found:")) {
    return new SodaError({
      sdMessage: `soda: ${error.message}`,
      hint: "Run `sd review list` to see live review sessions."
    });
  }
  return error;
}
function parseIfMatch(value) {
  if (value === void 0 || value.trim() === "") {
    return void 0;
  }
  const rev = Number(value);
  if (!Number.isInteger(rev) || rev < 0) {
    throw new SodaError({
      sdMessage: `soda: invalid -r rev '${value}'.`,
      hint: "Pass a non-negative integer session rev from `sd review show` or `sd review inbox`."
    });
  }
  return rev;
}
function parseStateFilter(value) {
  if (!value || !value.trim()) {
    return void 0;
  }
  const parts = value.split(",").map((part) => part.trim().toLowerCase()).filter(Boolean);
  const states = [];
  for (const part of parts) {
    if (!isReviewTaskState(part)) {
      throw new SodaError({
        sdMessage: `soda: invalid inbox state '${part}'.`,
        hint: "Use active, resolved, abandoned, waiting, claimed, idle, replied (comma-separated)."
      });
    }
    states.push(part);
  }
  function isReviewTaskState(value2) {
    return value2 === "active" || value2 === "resolved" || value2 === "abandoned" || value2 === "waiting" || value2 === "claimed" || value2 === "idle" || value2 === "replied";
  }
  return states.length === 1 ? states[0] : states;
}
function resolveNoteTarget(workspaceDir, sessionOpt, target) {
  const explicitSession = sessionOpt?.trim() || void 0;
  const token = target?.trim() || void 0;
  if (explicitSession) {
    const result = {
      sessionId: resolveSessionId(workspaceDir, explicitSession)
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
      sessionId: resolveSessionId(workspaceDir, void 0),
      threadId: token
    };
  }
  return { sessionId: resolveSessionId(workspaceDir, void 0) };
}
function resolveSessionId(workspaceDir, explicit) {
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
        hint: "Start a review with `sd vdiff` or `sd tdiff`, then run `sd review list`."
      });
    }
    throw new SodaError({
      sdMessage: "soda: multiple review sessions exist; pass a session id.",
      hint: `Candidates: ${sessions.map((session) => session.sessionId).join(", ")}. Use -s <id> for task verbs.`
    });
  }
  return picked;
}
function requireSession(workspaceDir, sessionId) {
  const session = readReviewSession(workspaceDir, sessionId);
  if (!session) {
    throw new SodaError({
      sdMessage: `soda: review session not found: ${sessionId}`,
      hint: "Run `sd review list` to see live review sessions."
    });
  }
  return session;
}
function pickDefaultSessionId(workspaceDir) {
  const sessions = listReviewSessions({ workspaceDir });
  const running = sessions.filter((session) => session.manifest.status === "running" && session.alive);
  if (running.length === 1) {
    return running[0]?.sessionId;
  }
  if (sessions.length === 1) {
    return sessions[0]?.sessionId;
  }
  return void 0;
}
function toListEntry(session) {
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
    url: session.runtime?.url ?? null
  };
}
function toTaskEntry(task) {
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
    lastReason: task.lastReason ?? null
  };
}
export {
  registerReview
};
