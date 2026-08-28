import http from "node:http";
import { randomBytes } from "node:crypto";
import { fs } from "../platform/hostFs.js";
import path from "node:path";
import { createReviewFsWatch, type ReviewFsWatchHandle } from "../review/fsWatch.js";
import type { BlameRecord } from "./blame.js";
import { renderVdiffHtml, type VdiffRecord, type VdiffSource } from "./html.js";
import { createPerfSink, type PerfRecorder } from "../platform/perf.js";
import type { JsonObject } from "../domain/json.js";
import { isObjectOrNull, isRuntimeBoolean, isRuntimeFunction, isRuntimeNumber, isRuntimeString } from "../domain/runtime-type.js";

// Persisted viewer layout for the history/source browser. Kept as a small file
// under the repo's `.sd/` state dir so collapse state and pane widths survive a
// relaunch even in a fresh browser profile. Never stored in env vars.
export interface VdiffLayout {
  histCollapsed: boolean;
  filesCollapsed: boolean;
  histW: number;
  filesW: number;
}

const LAYOUT_FILE = "vdiff-layout.json";
const LAYOUT_MIN_W = 130;
const LAYOUT_MAX_W = 520;
const DEFAULT_LAYOUT: VdiffLayout = { histCollapsed: false, filesCollapsed: false, histW: 240, filesW: 260 };

function clampWidth<TUnparsed>(value: TUnparsed, fallback: number): number {
  const n = isRuntimeNumber(value) && Number.isFinite(value) ? value : Number(value);
  if (!Number.isFinite(n)) {
    return fallback;
  }
  return Math.max(LAYOUT_MIN_W, Math.min(LAYOUT_MAX_W, Math.round(n)));
}

function sanitizeLayout(base: VdiffLayout, partial: JsonObject): VdiffLayout {
  return {
    histCollapsed: "histCollapsed" in partial ? Boolean(partial.histCollapsed) : base.histCollapsed,
    filesCollapsed: "filesCollapsed" in partial ? Boolean(partial.filesCollapsed) : base.filesCollapsed,
    histW: "histW" in partial ? clampWidth(partial.histW, base.histW) : base.histW,
    filesW: "filesW" in partial ? clampWidth(partial.filesW, base.filesW) : base.filesW,
  };
}

export function readVdiffLayout(stateDir: string): VdiffLayout {
  try {
    const raw = fs.readFileSync(path.join(stateDir, LAYOUT_FILE), "utf8");
    const parsed = JSON.parse(raw);
    if (parsed && isObjectOrNull(parsed) && !Array.isArray(parsed)) {
      return sanitizeLayout(DEFAULT_LAYOUT, parsed);
    }
  } catch {
    // Missing or malformed layout falls back to defaults so a first launch and a
    // corrupted file both start from a sane state.
  }
  return { ...DEFAULT_LAYOUT };
}

export function writeVdiffLayout(stateDir: string, partial: JsonObject): VdiffLayout {
  const next = sanitizeLayout(readVdiffLayout(stateDir), partial);
  fs.mkdirSync(stateDir, { recursive: true });
  fs.writeFileSync(path.join(stateDir, LAYOUT_FILE), JSON.stringify(next), "utf8");
  return next;
}

export interface VdiffServer {
  url: string;
  close: () => Promise<void>;
}

export type VdiffActionHandler = <TUnparsed>(action: TUnparsed) => Promise<VdiffRecord[]>;

type VdiffRequestContract = JsonObject;

export interface VdiffNoteInput {
  body?: string;
  file?: string;
  line?: number;
  hunkId?: string;
  actor?: string;
  taskId?: string;
  action?: "note" | "resolve" | "abandon";
}

interface VdiffNoteMessageContract {
  messageId: string;
  ts: string;
  role: string;
  actor: string;
  body: string;
}

interface VdiffNoteAnchorContract {
  file?: string;
  line?: number;
  hunkId?: string;
}

export interface VdiffThreadContract {
  taskId?: string;
  threadId?: string;
  status?: string;
  state?: string;
  queue?: string;
  needsAgent?: boolean;
  messages?: VdiffNoteMessageContract[];
  body?: string;
  createdAt?: string;
  updatedAt?: string;
  anchor?: VdiffNoteAnchorContract;
  actor?: string;
  claimedBy?: string;
  claimedAt?: string;
  lastMessage?: string;
  lastRole?: string;
  lastReason?: string;
}

export interface VdiffNoteResultContract {
  taskId: string;
  threadId?: string;
  status?: string;
  state: string;
  queue?: string;
  body: string;
  messages?: VdiffNoteMessageContract[];
  anchor?: VdiffNoteAnchorContract;
  openTaskCount: number;
  rev: number;
  threadRev?: number;
  sessionId: string;
}

export interface VdiffThreadsResultContract {
  threads: VdiffThreadContract[];
  threadRev: number;
  sessionId?: string;
}

export interface VdiffNavigateTargetContract {
  file: string;
  line?: number;
  hunkId?: string;
}

export interface VdiffNavigateCommandContract {
  id: string;
  type?: string;
  status?: string;
  target: VdiffNavigateTargetContract;
  ts?: string;
}

export interface VdiffNavigateAckInput {
  commandId: string;
  status: "applied" | "failed";
  error?: string;
}

export interface VdiffServerOptions {
  // Optional performance recorder for route timings and client perf batches.
  perf?: PerfRecorder | boolean;
  // Called once the page heartbeat goes idle and the server has closed itself.
  onIdleClose?: () => void;
  // How long after the last page activity before the server self-closes. Only
  // armed after a page has connected, so server-only mode (no window) keeps
  // running until Ctrl+C.
  idleGraceMs?: number;
  idleCheckMs?: number;
  // Shell-first: serve "/" as an empty shell that paints instantly and pulls
  // the diff from /data, instead of computing and inlining the whole bundle on
  // the initial document. Live server mode only; static --html keeps inlining.
  shellFirst?: boolean;
  // Lazy per-file content. When set, "/" + /data carry only the cheap file
  // manifest and the client fetches each file's full diff/content from /file on
  // demand. Absent means /data already carries every file's content.
  getFile?: (path: string, cl: string) => VdiffRecord[] | Promise<VdiffRecord[]>;
  // Lazy blame content for the requested file path/changelist/side. It is only
  // consulted when /blame is requested so the server can stay cheap during /data
  // startup or the initial page render.
  getBlame?: (path: string, cl: string, side: string) => BlameRecord[] | Promise<BlameRecord[]>;
  // Selectable diff sources for the history pane. When present, "/sources"
  // advertises the list and "/source?id=" lazily builds that source's bundle so
  // the viewer can swap the diff without recomputing anything at server start.
  getSources?: () => VdiffSource[] | Promise<VdiffSource[]>;
  // Build the record bundle for a previously advertised source id on demand. It
  // is only consulted after the id is validated against getSources so an
  // arbitrary client value never reaches the diff machinery.
  getSource?: (id: string) => VdiffRecord[] | Promise<VdiffRecord[]> | undefined;
  // Repo `.sd/` state directory used to persist the history viewer layout
  // (collapse state + pane widths). When present, "/layout" reads and writes it.
  layoutDir?: string;
  // Render the viewer in history mode: the three-pane source browser with the
  // commit-history rail. Off by default so ordinary single-diff sessions keep
  // the original two-pane layout.
  historyMode?: boolean;
  // Runtime-owned Live watch roots (usually the repo working tree). When set,
  // the server debounces FS events and bumps liveRevision so clients can poll
  // /data for generation-safe reload without owning the watcher themselves.
  watchRoots?: string[];
  // When true, the browser enables Live on first paint. Use only for mutable
  // pending working-set views — not stream/commit read-only previews.
  liveDefault?: boolean;
  // Optional note bridge into the unified review task journal. When absent,
  // POST /note reports that agent notes are unavailable for this session.
  // action defaults to "note" (create/append). resolve|abandon close a thread.
  onNote?: (input: VdiffNoteInput) => Promise<VdiffNoteResultContract>;
  // Optional thread list for the side panel. Cheap revision probe is separate.
  getThreads?: () => VdiffThreadsResultContract | Promise<VdiffThreadsResultContract>;
  getThreadRevision?: () => number;
  // Optional agent navigate bridge. Disk-backed pending commands are read on
  // /live; HTTP POST /navigate sets in-memory pending for snappy delivery.
  getPendingNavigate?: () => VdiffNavigateCommandContract | null;
  onNavigateAck?: (input: VdiffNavigateAckInput) => void;
}

const DEFAULT_IDLE_GRACE_MS = 90_000;
const DEFAULT_IDLE_CHECK_MS = 5_000;

export async function startVdiffServer(
  getRecords: () => VdiffRecord[] | Promise<VdiffRecord[]>,
  handleAction?: VdiffActionHandler,
  options?: VdiffServerOptions,
): Promise<VdiffServer> {
  const token = randomBytes(16).toString("hex");
  const host = "127.0.0.1";
  const perf = isRuntimeBoolean(options?.perf) ? (options.perf ? createPerfSink({ enabled: true }) : undefined) : options?.perf;
  const perfEnabled = Boolean(perf);

  // Lifetime is gated on the page heartbeat, not on the spawned browser child,
  // because a shared persistent profile can hand the URL to an existing browser
  // and let our child exit immediately. `armed` flips true on the first real
  // page activity so a never-opened server-only window does not self-close.
  let armed = false;
  let lastSeen = Date.now();
  let watchdog: NodeJS.Timeout | undefined;
  let liveRevision = 0;
  let pendingNavigate: VdiffNavigateCommandContract | null = null;
  let fsWatch: ReviewFsWatchHandle | undefined;
  const markActivity = (): void => {
    armed = true;
    lastSeen = Date.now();
  };
  const resolvePendingNavigate = () => {
    if (pendingNavigate) {
      return pendingNavigate;
    }
    return options?.getPendingNavigate?.() ?? null;
  };
  if (options?.watchRoots?.length) {
    fsWatch = createReviewFsWatch({
      roots: options.watchRoots,
      onChange() {
        liveRevision += 1;
      },
    });
  }

  let stopWatchdog = (): void => {};

  async function handleShutdown(req: http.IncomingMessage, res: http.ServerResponse): Promise<void> {
    if (req.method !== "POST") {
      writeText(res, 405, "method not allowed");
      return;
    }
    writeNoContent(res);
    res.once("finish", () => {
      setImmediate(() => {
        stopWatchdog();
        void close(server, { force: true }).then(() => options?.onIdleClose?.());
      });
    });
  }

  async function handlePerf(req: http.IncomingMessage, res: http.ServerResponse): Promise<void> {
    if (!perfEnabled) {
      writeText(res, 404, "not found");
      return;
    }
    if (req.method === "GET") {
      if (perf) {
        perf.startSpan("server:/perf");
      }
      try {
        const events = perf?.toJSON().events ?? [];
        writeJson(res, 200, { ok: true, data: events.map((event) => exposePerfEventSource(event)) });
      } finally {
        if (perf) {
          perf.endSpan("server:/perf");
        }
      }
      return;
    }
    if (req.method !== "POST") {
      writeText(res, 405, "method not allowed");
      return;
    }
    if (perf) {
      perf.startSpan("server:/perf");
    }
    try {
      const body = await readJson(req);
      const incoming: JsonObject | undefined = body && isObjectOrNull(body) && !Array.isArray(body)
        ? (/* SAFETY: asserted as JsonObject. */ body as JsonObject)
        : undefined;
      const events = Array.isArray(incoming?.events) ? incoming.events : [];
      for (const entry of events) {
        if (isRuntimeString(entry)) {
          perf?.recordEvent(entry, { source: "client" });
          continue;
        }
        if (entry && isObjectOrNull(entry) && !Array.isArray(entry)) {
          const event = /* SAFETY: asserted as JsonObject. */ entry as JsonObject;
          const name = isRuntimeString(event.name) ? event.name : undefined;
          if (!name) {
            continue;
          }
          const source = isRuntimeString(event.source) ? event.source : "client";
          const payload = event.payload;
          perf?.recordEvent(name, withClientSource(payload, source));
        }
      }
      writeJson(res, 200, { ok: true });
    } finally {
      if (perf) {
        perf.endSpan("server:/perf");
      }
    }
  }

  async function handleActionRoute(req: http.IncomingMessage, res: http.ServerResponse): Promise<void> {
    if (req.method !== "POST") {
      writeText(res, 405, "method not allowed");
      return;
    }
    if (!handleAction) {
      writeJson(res, 400, { ok: false, error: "vdiff actions are unavailable for captured diff input" });
      return;
    }
    const records = await handleAction(await readJson(req));
    writeJson(res, 200, { ok: true, data: records });
  }

  async function handleThreads(req: http.IncomingMessage, res: http.ServerResponse): Promise<void> {
    if (req.method !== "GET") {
      writeText(res, 405, "method not allowed");
      return;
    }
    if (!options?.getThreads) {
      writeJson(res, 400, { ok: false, error: "review threads are unavailable for this session" });
      return;
    }
    try {
      const data = await options.getThreads();
      writeJson(res, 200, { ok: true, data });
    } catch (error) {
      const message = error instanceof Error ? error.message : String(error);
      writeJson(res, 400, { ok: false, error: message });
    }
  }

  async function handleNote(req: http.IncomingMessage, res: http.ServerResponse): Promise<void> {
    if (req.method !== "POST") {
      writeText(res, 405, "method not allowed");
      return;
    }
    if (!options?.onNote) {
      writeJson(res, 400, { ok: false, error: "review notes are unavailable for this session" });
      return;
    }
    const raw = await readJson(req);
    const bodyObj: VdiffRequestContract = raw && isObjectOrNull(raw) && !Array.isArray(raw)
      ? (/* SAFETY: asserted as VdiffRequestContract. */ raw as VdiffRequestContract)
      : {};
    const actionRaw = isRuntimeString(bodyObj.action) ? bodyObj.action.trim() : "note";
    const action =
      actionRaw === "resolve" || actionRaw === "abandon" || actionRaw === "note"
        ? actionRaw
        : null;
    if (!action) {
      writeJson(res, 400, { ok: false, error: "note action must be note, resolve, or abandon" });
      return;
    }
    const text = isRuntimeString(bodyObj.body) ? bodyObj.body.trim() : "";
    if (action === "note" && !text) {
      writeJson(res, 400, { ok: false, error: "note body is required" });
      return;
    }
    const file = isRuntimeString(bodyObj.file) ? bodyObj.file : undefined;
    const hunkId = isRuntimeString(bodyObj.hunkId) ? bodyObj.hunkId : undefined;
    const actor = isRuntimeString(bodyObj.actor) ? bodyObj.actor : undefined;
    const taskId = isRuntimeString(bodyObj.taskId) ? bodyObj.taskId : undefined;
    let line: number | undefined;
    if (isRuntimeNumber(bodyObj.line) && Number.isInteger(bodyObj.line)) {
      line = bodyObj.line;
    } else if (isRuntimeString(bodyObj.line) && bodyObj.line.trim()) {
      const parsed = Number(bodyObj.line.trim());
      if (Number.isInteger(parsed)) {
        line = parsed;
      }
    }
    if ((action === "resolve" || action === "abandon") && !taskId?.trim()) {
      writeJson(res, 400, { ok: false, error: "taskId is required for resolve/abandon" });
      return;
    }
    try {
      const noteInput: VdiffNoteInput = { action };
      if (text) {
        noteInput.body = text;
      }
      if (file) {
        noteInput.file = file;
      }
      if (line !== undefined) {
        noteInput.line = line;
      }
      if (hunkId) {
        noteInput.hunkId = hunkId;
      }
      if (actor) {
        noteInput.actor = actor;
      }
      if (taskId) {
        noteInput.taskId = taskId;
      }
      const data = await options.onNote(noteInput);
      writeJson(res, 200, { ok: true, data });
    } catch (error) {
      const message = error instanceof Error ? error.message : String(error);
      writeJson(res, 400, { ok: false, error: message });
    }
  }

  async function handleNavigate(req: http.IncomingMessage, res: http.ServerResponse): Promise<void> {
    if (req.method !== "POST") {
      writeText(res, 405, "method not allowed");
      return;
    }
    const raw = await readJson(req);
    const bodyObj: VdiffRequestContract = raw && isObjectOrNull(raw) && !Array.isArray(raw)
      ? (/* SAFETY: asserted as VdiffRequestContract. */ raw as VdiffRequestContract)
      : {};
    if (bodyObj.ack === true) {
      const commandId = isRuntimeString(bodyObj.id) ? bodyObj.id : "";
      if (!commandId) {
        writeJson(res, 400, { ok: false, error: "navigate ack requires id" });
        return;
      }
      const status = bodyObj.status === "failed" ? "failed" : "applied";
      const error = isRuntimeString(bodyObj.error) ? bodyObj.error : undefined;
      if (pendingNavigate?.id === commandId) {
        pendingNavigate = null;
      }
      const ackInput: VdiffNavigateAckInput = { commandId, status };
      if (error) {
        ackInput.error = error;
      }
      options?.onNavigateAck?.(ackInput);
      writeJson(res, 200, { ok: true, data: { id: commandId, status } });
      return;
    }
    const id = isRuntimeString(bodyObj.id) ? bodyObj.id : "";
    const targetRaw: VdiffRequestContract | null = bodyObj.target && isObjectOrNull(bodyObj.target) && !Array.isArray(bodyObj.target)
      ? (/* SAFETY: asserted as VdiffRequestContract. */ bodyObj.target as VdiffRequestContract)
      : null;
    const file = isRuntimeString(targetRaw?.file) ? targetRaw.file.trim() : "";
    if (!id || !file) {
      writeJson(res, 400, { ok: false, error: "navigate requires id and target.file" });
      return;
    }
    let line: number | undefined;
    if (isRuntimeNumber(targetRaw?.line) && Number.isInteger(targetRaw.line)) {
      line = targetRaw.line;
    }
    const hunkId = isRuntimeString(targetRaw?.hunkId) ? targetRaw.hunkId : undefined;
    const target: VdiffNavigateTargetContract = { file };
    if (line !== undefined) {
      target.line = line;
    }
    if (hunkId) {
      target.hunkId = hunkId;
    }
    pendingNavigate = {
      id,
      type: "navigate",
      status: isRuntimeString(bodyObj.status) ? bodyObj.status : "pending",
      ts: isRuntimeString(bodyObj.ts) ? bodyObj.ts : undefined,
      target,
    };
    // Bump so Live clients that only watch revision also notice navigate.
    liveRevision += 1;
    writeJson(res, 200, { ok: true, data: pendingNavigate });
  }

  async function handleData(res: http.ServerResponse): Promise<void> {
    if (perf) {
      perf.startSpan("server:/data");
    }
    try {
      writeJson(res, 200, {
        ok: true,
        data: await getRecords(),
        liveRevision,
        watching: Boolean(fsWatch),
      });
    } finally {
      if (perf) {
        perf.endSpan("server:/data");
      }
    }
  }

  async function handleFile(requestUrl: URL, res: http.ServerResponse): Promise<void> {
    if (!options?.getFile) {
      writeJson(res, 400, { ok: false, error: "vdiff per-file content is unavailable for this input" });
      return;
    }
    const path = requestUrl.searchParams.get("path") ?? "";
    const cl = requestUrl.searchParams.get("cl") ?? "default";
    if (perf) {
      perf.startSpan("server:/file");
    }
    try {
      writeJson(res, 200, { ok: true, data: await options.getFile(path, cl) });
    } finally {
      if (perf) {
        perf.endSpan("server:/file");
      }
    }
  }

  async function handleBlame(req: http.IncomingMessage, requestUrl: URL, res: http.ServerResponse): Promise<void> {
    if (req.method !== "GET") {
      writeText(res, 405, "method not allowed");
      return;
    }
    if (!options?.getBlame) {
      writeJson(res, 400, { ok: false, error: "vdiff blame is unavailable for this input" });
      return;
    }
    const path = requestUrl.searchParams.get("path") ?? "";
    const cl = requestUrl.searchParams.get("cl") ?? "default";
    const rawSide = requestUrl.searchParams.get("side") ?? "target";
    const side = normalizeBlameSide(rawSide);
    if (!side) {
      writeJson(res, 400, { ok: false, error: `unsupported blame side: ${rawSide}` });
      return;
    }
    if (perf) {
      perf.startSpan("server:/blame");
    }
    try {
      writeJson(res, 200, { ok: true, data: await options.getBlame(path, cl, side) });
    } finally {
      if (perf) {
        perf.endSpan("server:/blame");
      }
    }
  }

  async function handleSources(res: http.ServerResponse): Promise<void> {
    if (!options?.getSources) {
      writeJson(res, 400, { ok: false, error: "vdiff sources are unavailable for this input" });
      return;
    }
    writeJson(res, 200, { ok: true, data: await options.getSources() });
  }

  async function handleSource(requestUrl: URL, res: http.ServerResponse): Promise<void> {
    if (!options?.getSource || !options?.getSources) {
      writeJson(res, 400, { ok: false, error: "vdiff sources are unavailable for this input" });
      return;
    }
    const id = requestUrl.searchParams.get("id") ?? "";
    // Validate against the advertised list so a client-supplied id can never
    // reach the diff machinery as an arbitrary ref.
    const known = await options.getSources();
    if (!known.some((source) => source.id === id)) {
      writeJson(res, 200, { ok: false, error: `unknown source id: ${id}` });
      return;
    }
    if (perf) {
      perf.startSpan("server:/source");
    }
    try {
      const data = await options.getSource(id);
      if (!data) {
        writeJson(res, 200, { ok: false, error: `no diff available for source: ${id}` });
        return;
      }
      writeJson(res, 200, { ok: true, data });
    } finally {
      if (perf) {
        perf.endSpan("server:/source");
      }
    }
  }

  async function handleLayout(req: http.IncomingMessage, res: http.ServerResponse): Promise<void> {
    if (req.method !== "GET" && req.method !== "POST") {
      writeText(res, 405, "method not allowed");
      return;
    }
    if (!options?.layoutDir) {
      if (req.method === "POST") {
        await readJson(req).catch(() => undefined);
      }
      writeJson(res, 200, { ok: true, data: { ...DEFAULT_LAYOUT } });
      return;
    }
    if (req.method === "POST") {
      const body = await readJson(req);
      const partial: JsonObject = body && isObjectOrNull(body) && !Array.isArray(body)
        ? (/* SAFETY: asserted as JsonObject. */ body as JsonObject)
        : {};
      writeJson(res, 200, { ok: true, data: writeVdiffLayout(options.layoutDir, partial) });
      return;
    }
    writeJson(res, 200, { ok: true, data: readVdiffLayout(options.layoutDir) });
  }

  async function handleRoot(res: http.ServerResponse): Promise<void> {
    if (options?.shellFirst) {
      if (perf) {
        perf.startSpan("server:root");
      }
      try {
        writeHtml(res, renderVdiffHtml([], undefined, {
          perfEnabled: perfEnabled,
          historyMode: Boolean(options?.historyMode),
          live: true,
          liveDefault: Boolean(options?.liveDefault),
        }));
      } finally {
        if (perf) {
          perf.endSpan("server:root");
        }
      }
      return;
    }
    if (perf) {
      perf.startSpan("server:root");
    }
    try {
      writeHtml(res, renderVdiffHtml(await getRecords(), undefined, {
        perfEnabled: perfEnabled,
        historyMode: Boolean(options?.historyMode),
        live: true,
        liveDefault: Boolean(options?.liveDefault),
      }));
    } finally {
      if (perf) {
        perf.endSpan("server:root");
      }
    }
  }

  function isKnownVdiffPath(pathname: string): boolean {
    if (pathname === "/") {
      return true;
    }
    if (pathname === "/data") {
      return true;
    }
    if (pathname === "/live") {
      return true;
    }
    if (pathname === "/file") {
      return true;
    }
    if (pathname === "/action") {
      return true;
    }
    if (pathname === "/note") {
      return true;
    }
    if (pathname === "/threads") {
      return true;
    }
    if (pathname === "/navigate") {
      return true;
    }
    if (pathname === "/blame") {
      return true;
    }
    if (pathname === "/sources") {
      return true;
    }
    if (pathname === "/source") {
      return true;
    }
    if (pathname === "/layout") {
      return true;
    }
    if (pathname === "/shutdown") {
      return true;
    }
    if (pathname === "/keepalive") {
      return true;
    }
    return perfEnabled && pathname === "/perf";
  }

  async function handleRequest(req: http.IncomingMessage, res: http.ServerResponse): Promise<void> {
    const authority = (isRuntimeString(req.headers.host) && req.headers.host.length > 0) ? req.headers.host : host;
    const requestUrl = new URL(req.url ?? "/", `http://${authority}`);
    if (requestUrl.pathname === "/healthz") {
      writeJson(res, 200, { ok: true });
      return;
    }
    if (!isKnownVdiffPath(requestUrl.pathname)) {
      writeText(res, 404, "not found");
      return;
    }
    if (requestUrl.searchParams.get("token") !== token) {
      writeText(res, 403, "forbidden");
      return;
    }
    if (requestUrl.pathname === "/shutdown") {
      await handleShutdown(req, res);
      return;
    }
    markActivity();
    if (requestUrl.pathname === "/keepalive") {
      writeNoContent(res);
      return;
    }
    if (requestUrl.pathname === "/perf") {
      await handlePerf(req, res);
      return;
    }
    if (requestUrl.pathname === "/action") {
      await handleActionRoute(req, res);
      return;
    }
    if (requestUrl.pathname === "/threads") {
      await handleThreads(req, res);
      return;
    }
    if (requestUrl.pathname === "/note") {
      await handleNote(req, res);
      return;
    }
    if (requestUrl.pathname === "/navigate") {
      await handleNavigate(req, res);
      return;
    }
    if (requestUrl.pathname === "/live") {
      const threadRev =
        isRuntimeFunction(options?.getThreadRevision) ? options.getThreadRevision() : 0;
      writeJson(res, 200, {
        ok: true,
        liveRevision,
        threadRev,
        watching: Boolean(fsWatch),
        pendingNavigate: resolvePendingNavigate(),
      });
      return;
    }
    if (requestUrl.pathname === "/data") {
      await handleData(res);
      return;
    }
    if (requestUrl.pathname === "/file") {
      await handleFile(requestUrl, res);
      return;
    }
    if (requestUrl.pathname === "/blame") {
      await handleBlame(req, requestUrl, res);
      return;
    }
    if (requestUrl.pathname === "/sources") {
      await handleSources(res);
      return;
    }
    if (requestUrl.pathname === "/source") {
      await handleSource(requestUrl, res);
      return;
    }
    if (requestUrl.pathname === "/layout") {
      await handleLayout(req, res);
      return;
    }
    await handleRoot(res);
  }

  const server = http.createServer(async (req, res) => {
    try {
      await handleRequest(req, res);
    } catch (err) {
      const message = err instanceof Error ? err.message : String(err);
      writeJson(res, 500, { ok: false, error: message });
    }
  });

  const port = await listen(server, host);

  stopWatchdog = (): void => {
    if (watchdog) {
      clearInterval(watchdog);
      watchdog = undefined;
    }
  };

  if (options?.onIdleClose) {
    const grace = options.idleGraceMs ?? DEFAULT_IDLE_GRACE_MS;
    const check = options.idleCheckMs ?? DEFAULT_IDLE_CHECK_MS;
    watchdog = setInterval(() => {
      if (!armed || Date.now() - lastSeen < grace) {
        return;
      }
      stopWatchdog();
      void close(server).then(() => options.onIdleClose?.());
    }, check);
    // The watchdog must not keep the process alive on its own; the listening
    // server already does that while a window is open.
    watchdog.unref();
  }

  return {
    url: `http://${host}:${port}/?token=${token}`,
    close: () => {
      stopWatchdog();
      fsWatch?.close();
      fsWatch = undefined;
      return close(server);
    },
  };
}

function listen(server: http.Server, host: string): Promise<number> {
  return new Promise((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, host, () => {
      server.off("error", reject);
      const address = server.address();
      if (!address || isRuntimeString(address)) {
        reject(new Error("vdiff server did not bind to a TCP port"));
        return;
      }
      resolve(address.port);
    });
  });
}

function close(server: http.Server, opts?: { force?: boolean }): Promise<void> {
  return new Promise((resolve, reject) => {
    server.close((err) => {
      if (err) {
        reject(err);
        return;
      }
      resolve();
    });
    server.closeIdleConnections?.();
    if (opts?.force) {
      server.closeAllConnections?.();
    }
  });
}

function readJson(req: http.IncomingMessage): Promise<object> {
  return new Promise((resolve, reject) => {
    let body = "";
    req.setEncoding("utf8");
    req.on("data", (chunk: string) => {
      body += chunk;
      if (body.length > 64 * 1024) {
        reject(new Error("request body too large"));
      }
    });
    req.on("end", () => {
      try {
        resolve(body ? JSON.parse(body) : {});
      } catch (err) {
        reject(err);
      }
    });
    req.on("error", reject);
  });
}

function writeHtml(res: http.ServerResponse, html: string): void {
  res.writeHead(200, {
    "Content-Type": "text/html; charset=utf-8",
    "Cache-Control": "no-store",
  });
  res.end(html);
}

function writeJson<TUnparsed>(res: http.ServerResponse, status: number, body: TUnparsed): void {
  res.writeHead(status, {
    "Content-Type": "application/json; charset=utf-8",
    "Cache-Control": "no-store",
  });
  res.end(JSON.stringify(body));
}

function writeNoContent(res: http.ServerResponse): void {
  res.writeHead(204, { "Cache-Control": "no-store" });
  res.end();
}

function writeText(res: http.ServerResponse, status: number, body: string): void {
  res.writeHead(status, {
    "Content-Type": "text/plain; charset=utf-8",
    "Cache-Control": "no-store",
  });
  res.end(body);
}

function withClientSource<TUnparsed>(payload: TUnparsed, source: string) {
  if (payload === undefined) {
    return { source };
  }
  if (payload && isObjectOrNull(payload) && !Array.isArray(payload)) {
    return { ...(payload), source };
  }
  return { source, value: payload };
}

type ExposePerfEventSourceResultContract = { name: string; payload?: unknown; source?: string };
function exposePerfEventSource(event: { name: string; payload?: unknown }): ExposePerfEventSourceResultContract {
  const payload = event.payload;
  if (payload && isObjectOrNull(payload) && !Array.isArray(payload)) {
    const source = (/* SAFETY: asserted as JsonObject. */ payload as JsonObject).source;
    if (isRuntimeString(source)) {
      return { ...event, source };
    }
  }
  return { ...event };
}

function normalizeBlameSide(rawSide: string): string | undefined {
  const normalized = rawSide.trim().toLowerCase();
  if (normalized === "target") {
    return "target";
  }
  if (normalized === "old" || normalized === "base") {
    return normalized;
  }
  if (normalized === "new" || normalized === "current" || normalized === "worktree") {
    return "new";
  }
  return undefined;
}
