import http from "node:http";
import { randomBytes } from "node:crypto";
import { renderVdiffHtml, type VdiffRecord } from "./html.js";
import { createPerfSink, type PerfRecorder } from "../platform/perf.js";

export interface VdiffServer {
  url: string;
  close: () => Promise<void>;
}

export type VdiffActionHandler = (action: unknown) => Promise<VdiffRecord[]>;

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
  getBlame?: (path: string, cl: string, side: string) => unknown | Promise<unknown>;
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
  const perf = typeof options?.perf === "boolean" ? (options.perf ? createPerfSink({ enabled: true }) : undefined) : options?.perf;
  const perfEnabled = Boolean(perf);

  // Lifetime is gated on the page heartbeat, not on the spawned browser child,
  // because a shared persistent profile can hand the URL to an existing browser
  // and let our child exit immediately. `armed` flips true on the first real
  // page activity so a never-opened server-only window does not self-close.
  let armed = false;
  let lastSeen = Date.now();
  let watchdog: NodeJS.Timeout | undefined;
  const markActivity = (): void => {
    armed = true;
    lastSeen = Date.now();
  };

  const server = http.createServer(async (req, res) => {
    try {
      const requestUrl = new URL(req.url ?? "/", `http://${req.headers.host ?? host}`);
      if (requestUrl.pathname === "/healthz") {
        writeJson(res, 200, { ok: true });
        return;
      }
      const isKnownPath =
        requestUrl.pathname === "/" ||
        requestUrl.pathname === "/data" ||
        requestUrl.pathname === "/file" ||
        requestUrl.pathname === "/action" ||
        requestUrl.pathname === "/blame" ||
        requestUrl.pathname === "/shutdown" ||
        requestUrl.pathname === "/keepalive" ||
        (perfEnabled && requestUrl.pathname === "/perf");
      if (!isKnownPath) {
        writeText(res, 404, "not found");
        return;
      }
      if (requestUrl.searchParams.get("token") !== token) {
        writeText(res, 403, "forbidden");
        return;
      }
      if (requestUrl.pathname === "/shutdown") {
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
        return;
      }
      markActivity();
      if (requestUrl.pathname === "/keepalive") {
        writeNoContent(res);
        return;
      }
      if (requestUrl.pathname === "/perf") {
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
          const incoming = body && typeof body === "object" && !Array.isArray(body) ? (body as Record<string, unknown>) : undefined;
          const events = Array.isArray(incoming?.events) ? incoming.events : [];
          for (const entry of events) {
            if (typeof entry === "string") {
              perf?.recordEvent(entry, { source: "client" });
              continue;
            }
            if (entry && typeof entry === "object" && !Array.isArray(entry)) {
              const event = entry as Record<string, unknown>;
              const name = typeof event.name === "string" ? event.name : undefined;
              if (!name) {
                continue;
              }
              const source = typeof event.source === "string" ? event.source : "client";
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
        return;
      }
      if (requestUrl.pathname === "/action") {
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
        return;
      }
      if (requestUrl.pathname === "/data") {
        if (perf) {
          perf.startSpan("server:/data");
        }
        try {
          writeJson(res, 200, { ok: true, data: await getRecords() });
        } finally {
          if (perf) {
            perf.endSpan("server:/data");
          }
        }
        return;
      }
      if (requestUrl.pathname === "/file") {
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
        return;
      }
      if (requestUrl.pathname === "/blame") {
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
        return;
      }
      if (options?.shellFirst) {
        // Empty shell: the client fetches /data after first paint. The diff is
        // computed on that request, off the window-open critical path.
        if (perf) {
          perf.startSpan("server:root");
        }
        try {
          writeHtml(res, renderVdiffHtml([], undefined, { perfEnabled: perfEnabled }));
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
        writeHtml(res, renderVdiffHtml(await getRecords(), undefined, { perfEnabled: perfEnabled }));
      } finally {
        if (perf) {
          perf.endSpan("server:root");
        }
      }
    } catch (err) {
      const message = err instanceof Error ? err.message : String(err);
      writeJson(res, 500, { ok: false, error: message });
    }
  });

  const port = await listen(server, host);

  const stopWatchdog = (): void => {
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
      if (!address || typeof address === "string") {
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

function readJson(req: http.IncomingMessage): Promise<unknown> {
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

function writeJson(res: http.ServerResponse, status: number, body: unknown): void {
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

function withClientSource(payload: unknown, source: string): unknown {
  if (payload === undefined) {
    return { source };
  }
  if (payload && typeof payload === "object" && !Array.isArray(payload)) {
    return { ...(payload as Record<string, unknown>), source };
  }
  return { source, value: payload };
}

function exposePerfEventSource(event: { name: string; payload?: unknown }): { name: string; payload?: unknown; source?: string } {
  const payload = event.payload;
  if (payload && typeof payload === "object" && !Array.isArray(payload)) {
    const source = (payload as Record<string, unknown>).source;
    if (typeof source === "string") {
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
