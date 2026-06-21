import http from "node:http";
import { randomBytes } from "node:crypto";
import { renderVdiffHtml, type VdiffRecord } from "./html.js";

export interface VdiffServer {
  url: string;
  close: () => Promise<void>;
}

export type VdiffActionHandler = (action: unknown) => Promise<VdiffRecord[]>;

export async function startVdiffServer(
  getRecords: () => VdiffRecord[] | Promise<VdiffRecord[]>,
  handleAction?: VdiffActionHandler,
): Promise<VdiffServer> {
  const token = randomBytes(16).toString("hex");
  const host = "127.0.0.1";
  const server = http.createServer(async (req, res) => {
    try {
      const requestUrl = new URL(req.url ?? "/", `http://${req.headers.host ?? host}`);
      if (requestUrl.pathname === "/healthz") {
        writeJson(res, 200, { ok: true });
        return;
      }
      if (requestUrl.pathname !== "/" && requestUrl.pathname !== "/data" && requestUrl.pathname !== "/action") {
        writeText(res, 404, "not found");
        return;
      }
      if (requestUrl.searchParams.get("token") !== token) {
        writeText(res, 403, "forbidden");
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
      const records = await getRecords();
      if (requestUrl.pathname === "/data") {
        writeJson(res, 200, { ok: true, data: records });
        return;
      }
      writeHtml(res, renderVdiffHtml(records));
    } catch (err) {
      const message = err instanceof Error ? err.message : String(err);
      writeJson(res, 500, { ok: false, error: message });
    }
  });

  const port = await listen(server, host);
  return {
    url: `http://${host}:${port}/?token=${token}`,
    close: () => close(server),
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

function close(server: http.Server): Promise<void> {
  return new Promise((resolve, reject) => {
    server.close((err) => {
      if (err) {
        reject(err);
        return;
      }
      resolve();
    });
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

function writeText(res: http.ServerResponse, status: number, body: string): void {
  res.writeHead(status, {
    "Content-Type": "text/plain; charset=utf-8",
    "Cache-Control": "no-store",
  });
  res.end(body);
}
