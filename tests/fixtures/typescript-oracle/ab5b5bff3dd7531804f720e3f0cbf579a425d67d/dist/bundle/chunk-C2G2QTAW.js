import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  REVIEW_SESSION_SCHEMA_VERSION,
  readReviewSession,
  readReviewSessionStructure,
  reviewSessionDir
} from "./chunk-VM3VG2GU.js";
import {
  atomicWriteFileSync
} from "./chunk-IPXSZ7BA.js";
import {
  fs
} from "./chunk-3HOS3ZNI.js";
import {
  isObjectOrNull,
  isRuntimeNumber,
  isRuntimeString
} from "./chunk-2XO6535U.js";

// src/review/fileIndex.ts
function getReviewFiles(bundle) {
  return (
    /* SAFETY: asserted as VdiffRecord[]. */
    (bundle ?? []).filter((record) => String(record.kind ?? "") === "file").sort(compareReviewFiles)
  );
}
function compareReviewFiles(a, b) {
  const pathCompare = normalizePath(getReviewFilePath(a)).localeCompare(normalizePath(getReviewFilePath(b)));
  if (pathCompare !== 0) {
    return pathCompare;
  }
  return getReviewFileCl(a).localeCompare(getReviewFileCl(b));
}
function normalizePath(path3) {
  return path3.split("\\").join("/");
}
function getReviewFilePath(file) {
  return isRuntimeString(file.path) ? file.path : "";
}
function getReviewFileCl(file) {
  return isRuntimeString(file.cl) && file.cl ? file.cl : "default";
}
function getReviewFileAction(file) {
  return isRuntimeString(file.action) ? file.action : "";
}
function coerceCount(value) {
  if (isRuntimeNumber(value) && Number.isFinite(value)) {
    return value;
  }
  if (isRuntimeString(value) && value.trim()) {
    const parsed = Number(value);
    return Number.isFinite(parsed) ? parsed : null;
  }
  return null;
}
function getReviewFileName(file) {
  const path3 = getReviewFilePath(file);
  const normalized = normalizePath(path3);
  const lastSlash = normalized.lastIndexOf("/");
  return lastSlash >= 0 ? normalized.slice(lastSlash + 1) : normalized;
}
function getReviewFilePathContext(file) {
  const path3 = getReviewFilePath(file);
  const normalized = normalizePath(path3);
  const lastSlash = normalized.lastIndexOf("/");
  return lastSlash > 0 ? normalized.slice(0, lastSlash) : "";
}
function getReviewFileAdditions(file) {
  const record = (
    /* SAFETY: asserted as JsonObject. */
    file
  );
  const direct = coerceCount(record.additions);
  if (direct !== null) {
    return direct;
  }
  const stats = record.stats;
  if (stats && isObjectOrNull(stats)) {
    const nested = coerceCount(
      /* SAFETY: asserted as JsonObject. */
      stats.additions
    );
    if (nested !== null) {
      return nested;
    }
  }
  return null;
}
function getReviewFileDeletions(file) {
  const record = (
    /* SAFETY: asserted as JsonObject. */
    file
  );
  const direct = coerceCount(record.deletions);
  if (direct !== null) {
    return direct;
  }
  const stats = record.stats;
  if (stats && isObjectOrNull(stats)) {
    const nested = coerceCount(
      /* SAFETY: asserted as JsonObject. */
      stats.deletions
    );
    if (nested !== null) {
      return nested;
    }
  }
  return null;
}
function createReviewFileIdentifier(file) {
  return getReviewFileCl(file) + String.fromCharCode(10) + getReviewFilePath(file);
}
function createReviewSelectableIdentifier(record) {
  const kind = String(record.kind ?? "");
  const nl = String.fromCharCode(10);
  if (kind === "file") {
    return createReviewFileIdentifier(record);
  }
  if (kind === "mergeChunk") {
    const ordinal = isRuntimeNumber(record.ordinal) ? String(record.ordinal) : String(record.chunk ?? "");
    return ["mergeChunk", getReviewFilePath(record), ordinal].join(nl);
  }
  if (kind === "merge") {
    return ["merge", getReviewFilePath(record)].join(nl);
  }
  return [kind, getReviewFilePath(record)].join(nl);
}
function buildReviewFileIndex(bundle) {
  const files = getReviewFiles(bundle).map((file) => ({
    id: createReviewFileIdentifier(file),
    path: getReviewFilePath(file),
    cl: getReviewFileCl(file),
    action: getReviewFileAction(file),
    name: getReviewFileName(file),
    pathContext: getReviewFilePathContext(file),
    additions: getReviewFileAdditions(file),
    deletions: getReviewFileDeletions(file)
  }));
  return { files, total: files.length };
}

// src/review/sessionStructure.ts
function buildReviewSessionStructure(input) {
  const index = buildReviewFileIndex(input.records);
  return {
    schemaVersion: REVIEW_SESSION_SCHEMA_VERSION,
    sessionId: input.sessionId,
    generatedAt: input.generatedAt ?? (/* @__PURE__ */ new Date()).toISOString(),
    files: index.files.map(toStructureFile)
  };
}
function filterReviewStructureFiles(structure, fileFilter) {
  if (!fileFilter) {
    return structure.files;
  }
  const needle = normalizePath2(fileFilter);
  return structure.files.filter((file) => {
    const path3 = normalizePath2(file.path);
    return path3 === needle || path3.endsWith(`/${needle}`) || file.id === fileFilter;
  });
}
function toStructureFile(entry) {
  return {
    id: entry.id,
    path: entry.path,
    cl: entry.cl,
    action: entry.action,
    additions: entry.additions,
    deletions: entry.deletions
  };
}
function normalizePath2(value) {
  return value.split("\\").join("/").replace(/^\.\//, "");
}

// src/review/taskJournal.ts
import path from "node:path";
var REVIEW_TASK_SCHEMA_VERSION = 1;
function normalizeReviewTaskAnchor(input) {
  const file = input.file?.trim() || void 0;
  const hunkId = input.hunkId?.trim() || void 0;
  let line;
  if (input.line !== void 0 && input.line !== null && String(input.line).trim() !== "") {
    const parsed = isRuntimeNumber(input.line) ? input.line : Number(String(input.line).trim());
    if (!Number.isInteger(parsed) || parsed < 1) {
      throw new Error("review note line must be a positive integer");
    }
    line = parsed;
  }
  if ((line !== void 0 || hunkId) && !file) {
    throw new Error("review note -l/-k require -f <file>");
  }
  if (!file && line === void 0 && !hunkId) {
    return void 0;
  }
  const anchor = {};
  if (file) {
    anchor.file = file;
  }
  if (line !== void 0) {
    anchor.line = line;
  }
  if (hunkId) {
    anchor.hunkId = hunkId;
  }
  return anchor;
}
var ReviewTaskConflictError = class extends Error {
  code = "review-task-conflict";
  constructor(message) {
    super(message);
    this.name = "ReviewTaskConflictError";
  }
};
var ReviewTaskNotFoundError = class extends Error {
  code = "review-task-not-found";
  constructor(message) {
    super(message);
    this.name = "ReviewTaskNotFoundError";
  }
};
var ReviewTaskStateError = class extends Error {
  code = "review-task-state";
  constructor(message) {
    super(message);
    this.name = "ReviewTaskStateError";
  }
};
function postReviewTask(input) {
  const session = requireSession(input.workspaceDir, input.sessionId);
  const now = isoNow(input.now);
  const body = input.body.trim();
  if (!body) {
    throw new Error("review task body is required");
  }
  const actor = input.actor?.trim() || "human";
  const tasks = projectTasks(readJournalEvents(session.dir));
  if (input.taskId) {
    const taskId2 = sanitizeTaskId(input.taskId);
    const existing = tasks.get(taskId2);
    if (existing) {
      appendEvent(session.dir, {
        schemaVersion: REVIEW_TASK_SCHEMA_VERSION,
        type: "task.message",
        ts: now,
        taskId: taskId2,
        role: "human",
        actor,
        messageId: mintMessageId(now, "h"),
        message: body,
        body,
        rev: session.manifest.rev
      });
      const openTaskCount = countOpenTasks(session.dir);
      bumpManifest(session.dir, session.manifest, { openTaskCount, now });
      return requireTask(session.dir, taskId2);
    }
    appendCreated(session.dir, session.manifest, {
      taskId: taskId2,
      body,
      actor,
      anchor: input.anchor,
      now
    });
    return requireTask(session.dir, taskId2);
  }
  const taskId = mintTaskId(now);
  appendCreated(session.dir, session.manifest, {
    taskId,
    body,
    actor,
    anchor: input.anchor,
    now
  });
  return requireTask(session.dir, taskId);
}
function listReviewTasks(input) {
  const session = requireSession(input.workspaceDir, input.sessionId);
  const tasks = [...projectTasks(readJournalEvents(session.dir)).values()];
  tasks.sort((a, b) => a.createdAt.localeCompare(b.createdAt) || a.taskId.localeCompare(b.taskId));
  if (!input.state) {
    return tasks;
  }
  const allowed = new Set(Array.isArray(input.state) ? input.state : [input.state]);
  return tasks.filter((task) => matchesStateFilter(task, allowed));
}
function claimReviewTask(input) {
  const session = requireSession(input.workspaceDir, input.sessionId);
  assertIfMatch(session.manifest.rev, input.ifMatchRev);
  const now = isoNow(input.now);
  const tasks = projectTasks(readJournalEvents(session.dir));
  const task = input.taskId ? tasks.get(sanitizeTaskId(input.taskId)) : [...tasks.values()].filter((entry) => entry.needsAgent && !entry.claimedBy).sort((a, b) => a.createdAt.localeCompare(b.createdAt) || a.taskId.localeCompare(b.taskId))[0];
  if (!task) {
    throw new ReviewTaskNotFoundError(
      input.taskId ? `review task not found: ${input.taskId}` : "review inbox has no waiting task"
    );
  }
  if (task.status !== "active") {
    throw new ReviewTaskStateError(
      `review task ${task.taskId} is ${task.status}, not active`
    );
  }
  if (task.claimedBy) {
    throw new ReviewTaskStateError(
      `review task ${task.taskId} is claimed by ${task.claimedBy}`
    );
  }
  if (!task.needsAgent) {
    throw new ReviewTaskStateError(
      `review task ${task.taskId} does not need an agent reply`
    );
  }
  const actor = input.actor?.trim() || "agent";
  appendEvent(session.dir, {
    schemaVersion: REVIEW_TASK_SCHEMA_VERSION,
    type: "task.claimed",
    ts: now,
    taskId: task.taskId,
    actor,
    rev: session.manifest.rev
  });
  const openTaskCount = countOpenTasks(session.dir);
  bumpManifest(session.dir, session.manifest, { openTaskCount, now });
  return requireTask(session.dir, task.taskId);
}
function releaseReviewTask(input) {
  return mutateOwnedTask(input, "task.released", (event, message) => {
    const reason = (input.reason ?? message ?? "").trim();
    if (!reason) {
      throw new Error("review task release requires -m <reason>");
    }
    event.reason = reason;
    event.message = reason;
  });
}
function replyReviewTask(input) {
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
function resolveReviewTask(input) {
  return mutateTerminal(input, "task.resolved");
}
function abandonReviewTask(input) {
  return mutateTerminal(input, "task.abandoned");
}
function mutateTerminal(input, type) {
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
  if (task.status !== "active") {
    throw new ReviewTaskStateError(
      `review task ${taskId} is ${task.status}; reopen with a human note before ${type === "task.resolved" ? "resolve" : "abandon"}`
    );
  }
  const actor = input.actor?.trim() || "agent";
  const event = {
    schemaVersion: REVIEW_TASK_SCHEMA_VERSION,
    type,
    ts: now,
    taskId,
    actor,
    rev: session.manifest.rev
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
function mutateOwnedTask(input, type, decorate) {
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
      `review task ${taskId} is ${task.status}; claim/reply only work on active threads`
    );
  }
  if (!task.claimedBy) {
    throw new ReviewTaskStateError(`review task ${taskId} is not claimed; claim it first`);
  }
  const actor = input.actor?.trim() || "agent";
  const event = {
    schemaVersion: REVIEW_TASK_SCHEMA_VERSION,
    type,
    ts: now,
    taskId,
    actor,
    rev: session.manifest.rev
  };
  decorate(event, input.message);
  appendEvent(session.dir, event);
  const openTaskCount = countOpenTasks(session.dir);
  bumpManifest(session.dir, session.manifest, { openTaskCount, now });
  return requireTask(session.dir, taskId);
}
function appendCreated(sessionDir, manifest, opts) {
  const messageId = mintMessageId(opts.now, "h");
  const event = {
    schemaVersion: REVIEW_TASK_SCHEMA_VERSION,
    type: "task.created",
    ts: opts.now,
    taskId: opts.taskId,
    body: opts.body,
    message: opts.body,
    messageId,
    role: "human",
    actor: opts.actor,
    rev: manifest.rev
  };
  if (opts.anchor) {
    event.anchor = opts.anchor;
  }
  appendEvent(sessionDir, event);
  const openTaskCount = countOpenTasks(sessionDir);
  bumpManifest(sessionDir, manifest, { openTaskCount, now: opts.now });
}
function requireSession(workspaceDir, sessionId) {
  const snap = readReviewSession(workspaceDir, sessionId);
  if (!snap) {
    throw new Error(`review session not found: ${sessionId}`);
  }
  return { dir: snap.dir, manifest: snap.manifest };
}
function requireTask(sessionDir, taskId) {
  const task = projectTasks(readJournalEvents(sessionDir)).get(taskId);
  if (!task) {
    throw new ReviewTaskNotFoundError(`review task not found: ${taskId}`);
  }
  return task;
}
function countOpenTasks(sessionDir) {
  let open = 0;
  for (const task of projectTasks(readJournalEvents(sessionDir)).values()) {
    if (task.status === "active") {
      open += 1;
    }
  }
  return open;
}
function matchesStateFilter(task, allowed) {
  if (allowed.has(task.status)) {
    return true;
  }
  if (allowed.has(task.queue)) {
    return true;
  }
  if (allowed.has("replied") && task.status === "active" && task.lastRole === "agent") {
    return true;
  }
  return false;
}
function projectTasks(events) {
  const tasks = /* @__PURE__ */ new Map();
  for (const event of events) {
    if (event.type === "task.created") {
      const body = String(event.body ?? event.message ?? "");
      const actor = event.actor?.trim() || "human";
      const messageId = event.messageId ?? `${event.taskId}-m0`;
      const msg = {
        messageId,
        ts: event.ts,
        role: "human",
        actor,
        body
      };
      const createdTask = {
        taskId: event.taskId,
        status: "active",
        messages: [msg],
        body,
        createdAt: event.ts,
        updatedAt: event.ts,
        actor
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
      const role = event.role === "agent" ? "agent" : "human";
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
        body
      });
      if (task.status !== "active") {
        task.status = "active";
        task.claimedBy = void 0;
        task.claimedAt = void 0;
        task.lastReason = void 0;
      }
      task.updatedAt = event.ts;
      tasks.set(event.taskId, finalizeTask(task));
      continue;
    }
    if (event.type === "task.claimed") {
      if (task.status === "active") {
        task.claimedBy = event.actor?.trim() || "agent";
        task.claimedAt = event.ts;
        task.lastReason = void 0;
        task.updatedAt = event.ts;
        tasks.set(event.taskId, finalizeTask(task));
      }
      continue;
    }
    if (event.type === "task.released") {
      if (task.status === "active") {
        task.claimedBy = void 0;
        task.claimedAt = void 0;
        task.lastReason = event.reason ?? event.message;
        task.updatedAt = event.ts;
        tasks.set(event.taskId, finalizeTask(task));
      }
      continue;
    }
    if (event.type === "task.replied") {
      const body = String(event.message ?? event.body ?? "").trim();
      if (body) {
        const actor = event.actor?.trim() || task.claimedBy || "agent";
        task.messages.push({
          messageId: event.messageId ?? `${event.taskId}-m${task.messages.length}`,
          ts: event.ts,
          role: "agent",
          actor,
          body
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
      task.claimedBy = void 0;
      task.claimedAt = void 0;
      if (event.message) {
        task.lastReason = void 0;
      }
      task.updatedAt = event.ts;
      const closed = finalizeTask(task);
      if (event.message) {
        closed.lastMessage = event.message;
      }
      tasks.set(event.taskId, closed);
      continue;
    }
    if (event.type === "task.abandoned") {
      task.status = "abandoned";
      task.claimedBy = void 0;
      task.claimedAt = void 0;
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
function finalizeTask(task) {
  const last = task.messages[task.messages.length - 1];
  const lastRole = last?.role;
  const lastMessage = last?.body ?? task.lastMessage;
  const needsAgent = task.status === "active" && lastRole === "human" && !task.claimedBy;
  let queue = "idle";
  if (task.status === "active") {
    if (task.claimedBy) {
      queue = "claimed";
    } else if (needsAgent) {
      queue = "waiting";
    } else {
      queue = "idle";
    }
  }
  const state = task.status === "active" ? queue : task.status;
  const projected = {
    taskId: task.taskId,
    threadId: task.taskId,
    status: task.status,
    state,
    queue,
    needsAgent,
    messages: task.messages,
    body: task.body || task.messages[0]?.body || "",
    createdAt: task.createdAt,
    updatedAt: task.updatedAt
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
function readJournalEvents(sessionDir) {
  const journalPath = path.join(sessionDir, "journal.ndjson");
  if (!fs.existsSync(journalPath)) {
    return [];
  }
  const text = fs.readFileSync(journalPath, "utf8");
  if (!text.trim()) {
    return [];
  }
  const events = [];
  for (const line of text.split(/\r?\n/)) {
    if (!line.trim()) {
      continue;
    }
    try {
      const raw = (
        /* SAFETY: asserted as Partial<ReviewTaskEvent>. */
        JSON.parse(line)
      );
      if (raw.schemaVersion !== REVIEW_TASK_SCHEMA_VERSION) {
        continue;
      }
      if (raw.type !== "task.created" && raw.type !== "task.message" && raw.type !== "task.claimed" && raw.type !== "task.released" && raw.type !== "task.replied" && raw.type !== "task.resolved" && raw.type !== "task.abandoned") {
        continue;
      }
      if (!isRuntimeString(raw.taskId) || !raw.taskId) {
        continue;
      }
      const role = raw.role === "human" || raw.role === "agent" ? raw.role : void 0;
      const event = {
        schemaVersion: REVIEW_TASK_SCHEMA_VERSION,
        type: raw.type,
        ts: String(raw.ts ?? ""),
        taskId: raw.taskId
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
    }
  }
  return events;
}
function appendEvent(sessionDir, event) {
  const journalPath = path.join(sessionDir, "journal.ndjson");
  fs.mkdirSync(sessionDir, { recursive: true });
  fs.appendFileSync(journalPath, `${JSON.stringify(event)}
`, "utf8");
}
function bumpManifest(sessionDir, manifest, opts) {
  const next = {
    ...manifest,
    openTaskCount: opts.openTaskCount,
    updatedAt: opts.now,
    rev: manifest.rev + 1,
    schemaVersion: REVIEW_SESSION_SCHEMA_VERSION
  };
  atomicWriteFileSync(path.join(sessionDir, "manifest.json"), `${JSON.stringify(next)}
`);
}
function assertIfMatch(currentRev, ifMatchRev) {
  if (ifMatchRev === void 0) {
    return;
  }
  if (ifMatchRev !== currentRev) {
    throw new ReviewTaskConflictError(
      `review session rev mismatch: expected ${ifMatchRev}, current ${currentRev}`
    );
  }
}
function isoNow(now) {
  return (now ?? (() => /* @__PURE__ */ new Date()))().toISOString();
}
function mintTaskId(nowIso) {
  const stamp = nowIso.replace(/[^0-9]/g, "").slice(0, 14);
  const rand = Math.floor(Math.random() * 36 ** 4).toString(36).padStart(4, "0");
  return `t-${stamp}-${rand}`;
}
function mintMessageId(nowIso, prefix) {
  const stamp = nowIso.replace(/[^0-9]/g, "").slice(0, 17);
  const rand = Math.floor(Math.random() * 36 ** 3).toString(36).padStart(3, "0");
  return `${prefix}-${stamp}-${rand}`;
}
function sanitizeTaskId(taskId) {
  const cleaned = taskId.trim().replace(/[^a-zA-Z0-9._-]+/g, "-");
  if (!cleaned) {
    throw new Error("review task id is required");
  }
  return cleaned;
}
function taskJournalPath(workspaceDir, sessionId) {
  return path.join(reviewSessionDir(workspaceDir, sessionId), "journal.ndjson");
}
function reviewThreadRevision(workspaceDir, sessionId) {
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

// src/review/navigate.ts
import path2 from "node:path";
var REVIEW_NAV_SCHEMA_VERSION = 1;
var REVIEW_NAVIGATE_CAPABILITY = "navigate";
function runtimeHasNavigateCapability(runtime) {
  if (!runtime) {
    return false;
  }
  const caps = runtime.capabilities ?? [];
  return caps.includes(REVIEW_NAVIGATE_CAPABILITY);
}
function readPendingReviewNavigate(workspaceDir, sessionId) {
  const command = readReviewNavigateCommand(workspaceDir, sessionId);
  if (!command) {
    return null;
  }
  if (command.status === "pending" || command.status === "accepted") {
    return command;
  }
  return null;
}
function readReviewNavigateCommand(workspaceDir, sessionId) {
  const filePath = commandPath(reviewSessionDir(workspaceDir, sessionId));
  if (!fs.existsSync(filePath)) {
    return null;
  }
  try {
    const raw = (
      /* SAFETY: asserted as Partial<ReviewNavigateCommand>. */
      JSON.parse(fs.readFileSync(filePath, "utf8"))
    );
    if (raw.schemaVersion !== REVIEW_NAV_SCHEMA_VERSION || raw.type !== "navigate") {
      return null;
    }
    if (!isRuntimeString(raw.id) || !raw.id) {
      return null;
    }
    if (!isObjectOrNull(raw.target) || raw.target === null || !isRuntimeString(raw.target.file) || !raw.target.file.trim()) {
      return null;
    }
    const target = {
      file: raw.target.file.trim()
    };
    if (isRuntimeNumber(raw.target.line)) {
      target.line = raw.target.line;
    }
    if (isRuntimeString(raw.target.hunkId) && raw.target.hunkId) {
      target.hunkId = raw.target.hunkId;
    }
    const command = {
      schemaVersion: REVIEW_NAV_SCHEMA_VERSION,
      type: "navigate",
      id: raw.id,
      ts: String(raw.ts ?? ""),
      status: raw.status || "pending",
      target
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
function ackReviewNavigateCommand(input) {
  const current = readReviewNavigateCommand(input.workspaceDir, input.sessionId);
  if (!current || current.id !== input.commandId) {
    return null;
  }
  const now = (input.now ?? (() => /* @__PURE__ */ new Date()))().toISOString();
  const next = {
    ...current,
    status: input.status,
    ts: now
  };
  if (input.error) {
    next.error = input.error;
  }
  writeCommand(reviewSessionDir(input.workspaceDir, input.sessionId), next);
  const event = {
    schemaVersion: REVIEW_NAV_SCHEMA_VERSION,
    type: input.status === "applied" ? "nav.applied" : "nav.failed",
    ts: now,
    commandId: current.id,
    target: current.target
  };
  if (input.error) {
    event.error = input.error;
  }
  appendNavJournal(reviewSessionDir(input.workspaceDir, input.sessionId), event);
  return next;
}
async function requestReviewNavigate(input) {
  const session = readReviewSession(
    input.workspaceDir,
    input.sessionId,
    input.isProcessAlive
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
      rev: session.manifest.rev
    };
  }
  let target;
  try {
    const anchor = normalizeReviewTaskAnchor({
      file,
      line: input.line,
      hunkId: input.hunkId
    });
    target = {
      file
    };
    if (anchor?.line !== void 0) {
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
      rev: session.manifest.rev
    };
  }
  if (!session.alive || !session.runtime) {
    return unavailable(
      session.sessionId,
      false,
      false,
      "review session is not live",
      session.manifest.rev,
      target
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
      target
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
        rev: session.manifest.rev
      };
    }
  }
  const now = (input.now ?? (() => /* @__PURE__ */ new Date()))().toISOString();
  const command = {
    schemaVersion: REVIEW_NAV_SCHEMA_VERSION,
    type: "navigate",
    id: `nav-${Date.now().toString(36)}`,
    ts: now,
    status: "pending",
    target,
    actor: input.actor?.trim() || "agent"
  };
  writeCommand(session.dir, command);
  const event = {
    schemaVersion: REVIEW_NAV_SCHEMA_VERSION,
    type: "nav.requested",
    ts: now,
    commandId: command.id,
    target,
    actor: command.actor
  };
  appendNavJournal(session.dir, event);
  let notifiedWorker = false;
  if (session.runtime.url) {
    const notify = input.notifyWorker ?? defaultNotifyWorker;
    notifiedWorker = await notify(session.runtime.url, command);
  }
  const accepted = { ...command, status: "accepted" };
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
    rev: session.manifest.rev
  };
}
function unavailable(sessionId, alive, capability, reason, rev, target = null) {
  return {
    status: "unavailable",
    capability,
    sessionId,
    alive,
    commandId: null,
    target,
    reason,
    notifiedWorker: false,
    rev
  };
}
function commandPath(sessionDir) {
  return path2.join(sessionDir, "runtime", "command.json");
}
function writeCommand(sessionDir, command) {
  fs.mkdirSync(path2.join(sessionDir, "runtime"), { recursive: true });
  atomicWriteFileSync(commandPath(sessionDir), `${JSON.stringify(command)}
`);
}
function appendNavJournal(sessionDir, event) {
  const journalPath = path2.join(sessionDir, "journal.ndjson");
  fs.mkdirSync(sessionDir, { recursive: true });
  fs.appendFileSync(journalPath, `${JSON.stringify(event)}
`, "utf8");
}
async function defaultNotifyWorker(url, command) {
  try {
    const endpoint = new URL(url);
    endpoint.pathname = "/navigate";
    const res = await fetch(endpoint, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(command),
      signal: AbortSignal.timeout(750)
    });
    return res.ok;
  } catch {
    return false;
  }
}

export {
  getReviewFiles,
  getReviewFilePath,
  getReviewFileCl,
  getReviewFileAction,
  getReviewFileName,
  getReviewFilePathContext,
  getReviewFileAdditions,
  getReviewFileDeletions,
  createReviewFileIdentifier,
  createReviewSelectableIdentifier,
  buildReviewFileIndex,
  buildReviewSessionStructure,
  filterReviewStructureFiles,
  normalizeReviewTaskAnchor,
  ReviewTaskConflictError,
  ReviewTaskNotFoundError,
  ReviewTaskStateError,
  postReviewTask,
  listReviewTasks,
  claimReviewTask,
  releaseReviewTask,
  replyReviewTask,
  resolveReviewTask,
  abandonReviewTask,
  reviewThreadRevision,
  readPendingReviewNavigate,
  ackReviewNavigateCommand,
  requestReviewNavigate
};
