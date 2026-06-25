import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { startVdiffServer } from "../../src/vdiff/server.js";
import type { VdiffRecord } from "../../src/vdiff/html.js";

const records: VdiffRecord[] = [{ kind: "meta", head: "HEAD" }];

async function waitFor(predicate: () => boolean, timeoutMs: number): Promise<boolean> {
  const start = Date.now();
  while (Date.now() - start < timeoutMs) {
    if (predicate()) {
      return true;
    }
    await new Promise((r) => setTimeout(r, 10));
  }
  return predicate();
}

describe("vdiff server lifecycle", () => {
  it("answers /keepalive with 204 when the token matches", async () => {
    const server = await startVdiffServer(() => records);
    try {
      const url = new URL(server.url);
      url.pathname = "/keepalive";
      const res = await fetch(url);
      assert.equal(res.status, 204);
      await res.arrayBuffer();
    } finally {
      await server.close();
    }
  });

  it("self-closes after the heartbeat goes idle, but only once a page has connected", async () => {
    let idleClosed = false;
    const server = await startVdiffServer(() => records, undefined, {
      onIdleClose: () => {
        idleClosed = true;
      },
      idleGraceMs: 40,
      idleCheckMs: 10,
    });
    let closedEarly = true;
    try {
      // No page has connected yet: the watchdog must NOT close (server-only mode waits for Ctrl+C).
      const stayedOpen = await waitFor(() => idleClosed, 120);
      assert.equal(stayedOpen, false, "server stays open until a page connects");

      // A page connects (heartbeat). After it stops pinging, the grace elapses and the server closes.
      const url = new URL(server.url);
      url.pathname = "/keepalive";
      const ping = await fetch(url);
      await ping.arrayBuffer();

      const closed = await waitFor(() => idleClosed, 2000);
      assert.equal(closed, true, "server self-closes once the heartbeat goes idle past the grace window");
      closedEarly = false;
    } finally {
      if (closedEarly) {
        await server.close();
      }
    }
  });

  it("shell-first serves an instant empty document and moves the bundle to /data", async () => {
    const bundle: VdiffRecord[] = [
      { kind: "meta", head: "HEAD" },
      { kind: "file", path: "f.txt", cl: "default", action: "edit" },
    ];
    const server = await startVdiffServer(() => bundle, undefined, { shellFirst: true });
    try {
      const rootRes = await fetch(server.url);
      const rootHtml = await rootRes.text();
      assert.match(rootHtml, /data-sd-vdiff-data/, "the shell still ships the client");
      assert.doesNotMatch(rootHtml, /f\.txt/, "the shell does not inline the diff bundle");

      const dataUrl = new URL(server.url);
      dataUrl.pathname = "/data";
      const dataRes = await fetch(dataUrl);
      const data = await dataRes.json() as { ok: boolean; data: Array<Record<string, unknown>> };
      assert.equal(data.ok, true);
      assert.ok(data.data.some((r) => r.path === "f.txt"), "/data carries the bundle");
    } finally {
      await server.close();
    }
  });
});
