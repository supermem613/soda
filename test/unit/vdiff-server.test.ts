import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { readFileSync } from "node:fs";
import { mkdtempSync, rmSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { startVdiffServer } from "../../src/vdiff/server.js";
import type { VdiffRecord } from "../../src/vdiff/html.js";
import type { VdiffServerOptions } from "../../src/vdiff/server.js";
import { selectBlameContent } from "../../src/vdiff/blame.js";
import type { JsonObject } from "../../src/domain/json.js";
import { isRuntimeString, runtimeTypeName } from "../../src/domain/runtime-type.js";

const vdiffCommandSourcePath = fileURLToPath(new URL("../../src/commands/vdiff.ts", import.meta.url));
const vdiffProviderSourcePath = fileURLToPath(new URL("../../src/review/providers.ts", import.meta.url));
type NoteInput = Parameters<NonNullable<VdiffServerOptions["onNote"]>>[0];

const sourceBundleA: VdiffRecord[] = [
  { kind: "meta", head: "aaaaaaa" },
  { kind: "file", path: "a.txt", cl: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", action: "edit" },
];
const sourceBundleB: VdiffRecord[] = [{ kind: "meta", head: "bbbbbbb" }];

function lookupSourceBundle(sourceId: string): VdiffRecord[] | undefined {
  if (sourceId === "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa") {
    return sourceBundleA;
  }
  if (sourceId === "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb") {
    return sourceBundleB;
  }
  return undefined;
}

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

  it("posts /note through onNote when provided", async () => {
    const seen: NoteInput[] = [];
    const server = await startVdiffServer(() => records, undefined, {
      onNote: async (input) => {
        seen.push(input);
        return {
          taskId: "t-note",
          state: "waiting",
          body: input.body ?? "",
          anchor: input.file ? { file: input.file, line: input.line } : undefined,
          openTaskCount: 1,
          rev: 2,
          sessionId: "sess-note",
        };
      },
    });
    try {
      const url = new URL(server.url);
      url.pathname = "/note";
      const res = await fetch(url, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ body: "fix me", file: "a.ts", line: 9 }),
      });
      assert.equal(res.status, 200);
      // SAFETY: /note returns the route's task envelope asserted below.
      const json = await res.json() as { ok: boolean; data: { taskId: string } };
      assert.equal(json.ok, true);
      assert.equal(json.data.taskId, "t-note");
      assert.equal(seen[0]?.body, "fix me");
      assert.equal(seen[0]?.file, "a.ts");
      assert.equal(seen[0]?.line, 9);
    } finally {
      await server.close();
    }
  });

  it("posts /note resolve/abandon and serves /threads + threadRev on /live", async () => {
    const seen: NoteInput[] = [];
    const server = await startVdiffServer(() => records, undefined, {
      onNote: async (input) => {
        seen.push(input);
        return {
          taskId: String(input.taskId || "t-1"),
          threadId: String(input.taskId || "t-1"),
          status: input.action === "resolve" ? "resolved" : input.action === "abandon" ? "abandoned" : "active",
          state: input.action === "resolve" ? "resolved" : "waiting",
          queue: "idle",
          body: input.body ?? "hi",
          messages: [{ messageId: "m1", ts: "t", role: "human", actor: "human", body: input.body ?? "hi" }],
          openTaskCount: input.action === "note" ? 1 : 0,
          rev: 3,
          threadRev: 4,
          sessionId: "sess-threads",
        };
      },
      getThreads: async () => ({
        threads: [{ taskId: "t-1", status: "active", body: "hi", messages: [] }],
        threadRev: 4,
        sessionId: "sess-threads",
      }),
      getThreadRevision: () => 4,
    });
    try {
      const noteUrl = new URL(server.url);
      noteUrl.pathname = "/note";
      const resolveRes = await fetch(noteUrl, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ action: "resolve", taskId: "t-1" }),
      });
      assert.equal(resolveRes.status, 200);
      assert.equal(seen[0]?.action, "resolve");
      assert.equal(seen[0]?.taskId, "t-1");

      const threadsUrl = new URL(server.url);
      threadsUrl.pathname = "/threads";
      const threadsRes = await fetch(threadsUrl);
      assert.equal(threadsRes.status, 200);
      // SAFETY: /threads returns the route's thread envelope asserted below.
      const threadsJson = await threadsRes.json() as {
        ok: boolean;
        data: { threadRev: number; threads: Array<{ taskId: string }> };
      };
      assert.equal(threadsJson.ok, true);
      assert.equal(threadsJson.data.threadRev, 4);
      assert.equal(threadsJson.data.threads[0]?.taskId, "t-1");

      const liveUrl = new URL(server.url);
      liveUrl.pathname = "/live";
      const liveRes = await fetch(liveUrl);
      // SAFETY: /live returns the route's live envelope asserted below.
      const liveJson = await liveRes.json() as { ok: boolean; threadRev: number };
      assert.equal(liveJson.ok, true);
      assert.equal(liveJson.threadRev, 4);
    } finally {
      await server.close();
    }
  });

  it("rejects /note when onNote is absent", async () => {
    const server = await startVdiffServer(() => records);
    try {
      const url = new URL(server.url);
      url.pathname = "/note";
      const res = await fetch(url, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ body: "x" }),
      });
      assert.equal(res.status, 400);
      // SAFETY: /note error response matches the asserted error envelope.
      const json = await res.json() as { ok: boolean; error: string };
      assert.equal(json.ok, false);
      assert.match(json.error, /unavailable/i);
    } finally {
      await server.close();
    }
  });

  it("posts /navigate and surfaces pendingNavigate on /live until ack", async () => {
    const acks: Array<{ commandId: string; status: string }> = [];
    const server = await startVdiffServer(() => records, undefined, {
      onNavigateAck: (input) => {
        acks.push({ commandId: input.commandId, status: input.status });
      },
    });
    try {
      const navUrl = new URL(server.url);
      navUrl.pathname = "/navigate";
      const post = await fetch(navUrl, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          id: "nav-abc",
          type: "navigate",
          status: "pending",
          target: { file: "src/a.ts", line: 4 },
        }),
      });
      assert.equal(post.status, 200);

      const liveUrl = new URL(server.url);
      liveUrl.pathname = "/live";
      const live = await fetch(liveUrl);
      assert.equal(live.status, 200);
      // SAFETY: /live returns the pending navigate envelope asserted below.
      const liveJson = await live.json() as {
        ok: boolean;
        pendingNavigate: { id: string; target: { file: string } } | null;
      };
      assert.equal(liveJson.ok, true);
      assert.equal(liveJson.pendingNavigate?.id, "nav-abc");
      assert.equal(liveJson.pendingNavigate?.target.file, "src/a.ts");

      const ack = await fetch(navUrl, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ ack: true, id: "nav-abc", status: "applied" }),
      });
      assert.equal(ack.status, 200);
      assert.deepEqual(acks, [{ commandId: "nav-abc", status: "applied" }]);

      const liveAfter = await fetch(liveUrl);
      // SAFETY: /live returns the pending navigate envelope asserted below.
      const liveAfterJson = await liveAfter.json() as { pendingNavigate: unknown };
      assert.equal(liveAfterJson.pendingNavigate, null);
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
      type AssertionContract = { ok: boolean; data: Array<JsonObject> };
const data = /* SAFETY: asserted as AssertionContract. */ await dataRes.json() as AssertionContract;
      assert.equal(data.ok, true);
      assert.ok(data.data.some((r) => r.path === "f.txt"), "/data carries the bundle");
    } finally {
      await server.close();
    }
  });

  it("serves a full per-file record from /file when a file provider is given", async () => {
    const manifest: VdiffRecord[] = [
      { kind: "meta", head: "HEAD" },
      { kind: "file", path: "f.txt", cl: "default", action: "edit" },
    ];
    const full: VdiffRecord[] = [
      { kind: "file", path: "f.txt", cl: "default", action: "edit", oldContent: "a\nb\n", newContent: "a\nB\n", diff: "@@ -1,2 +1,2 @@\n a\n-b\n+B" },
    ];
    const server = await startVdiffServer(() => manifest, undefined, {
      shellFirst: true,
      getFile: (path, cl) => (path === "f.txt" && cl === "default" ? full : []),
    });
    try {
      const dataUrl = new URL(server.url);
      dataUrl.pathname = "/data";
      type AssertionContract2 = { ok: boolean; data: Array<JsonObject> };
const data = /* SAFETY: asserted as AssertionContract2. */ await (await fetch(dataUrl)).json() as AssertionContract2;
      assert.ok(data.data.some((r) => r.path === "f.txt"), "/data carries the cheap manifest");
      const manifestRecord = data.data.find((r) => r.path === "f.txt");
      assert.ok(manifestRecord && manifestRecord.kind === "file", "/data carries the manifest row for the file");
      assert.ok(!data.data.some((r) => isRuntimeString(r.oldContent)), "the manifest carries no file content");

      const fileUrl = new URL(server.url);
      fileUrl.pathname = "/file";
      fileUrl.searchParams.set("path", "f.txt");
      fileUrl.searchParams.set("cl", "default");
      const fileRes = await fetch(fileUrl);
      assert.equal(fileRes.status, 200);
      type AssertionContract3 = { ok: boolean; data: Array<JsonObject> };
const filePayload = /* SAFETY: asserted as AssertionContract3. */ await fileRes.json() as AssertionContract3;
      assert.equal(filePayload.ok, true);
      const rec = filePayload.data.find((r) => r.path === "f.txt");
      assert.ok(rec && rec.oldContent === "a\nb\n", "/file carries the full file content");
    } finally {
      await server.close();
    }
  });

  it("serves /blame lazily and token-gates it through an injected provider", async () => {
    let callCount = 0;
    const providerCalls: Array<{ path: string; cl: string; side: string }> = [];
    const server = await startVdiffServer(() => records, undefined, {
      getBlame: async (path, cl, side) => {
        callCount += 1;
        providerCalls.push({ path, cl, side });
        return [{
          line: 1,
          commit: "abc123",
          author: "tester",
          email: "tester@example.com",
          date: "2020-01-01",
          summary: "seed",
          synthetic: false,
          allZero: false,
          commitToCl: "abc123",
        }];
      },
    });
    try {
      const dataUrl = new URL(server.url);
      dataUrl.pathname = "/data";
      const dataRes = await fetch(dataUrl);
      assert.equal(dataRes.status, 200);
      assert.equal(callCount, 0, "blame provider is not consulted during /data startup");

      const deniedUrl = new URL(server.url);
      deniedUrl.pathname = "/blame";
      deniedUrl.searchParams.set("path", "f.txt");
      deniedUrl.searchParams.set("cl", "default");
      deniedUrl.searchParams.set("side", "new");
      deniedUrl.searchParams.delete("token");
      const deniedRes = await fetch(deniedUrl);
      assert.equal(deniedRes.status, 403, "/blame is token-gated");

      const blameUrl = new URL(server.url);
      blameUrl.pathname = "/blame";
      blameUrl.searchParams.set("path", "f.txt");
      blameUrl.searchParams.set("cl", "default");
      blameUrl.searchParams.set("side", "new");
      const blameRes = await fetch(blameUrl);
      assert.equal(blameRes.status, 200);
      type AssertionContract4 = { ok: boolean; data: Array<JsonObject> };
const payload = /* SAFETY: asserted as AssertionContract4. */ await blameRes.json() as AssertionContract4;
      assert.equal(payload.ok, true);
      assert.deepEqual(payload.data, [{
        line: 1,
        commit: "abc123",
        author: "tester",
        email: "tester@example.com",
        date: "2020-01-01",
        summary: "seed",
        synthetic: false,
        allZero: false,
        commitToCl: "abc123",
      }]);
      assert.equal(callCount, 1, "blame provider is consulted only after /blame is requested");
      assert.deepEqual(providerCalls[0], { path: "f.txt", cl: "default", side: "new" });

      const oldBlameUrl = new URL(server.url);
      oldBlameUrl.pathname = "/blame";
      oldBlameUrl.searchParams.set("path", "f.txt");
      oldBlameUrl.searchParams.set("cl", "default");
      oldBlameUrl.searchParams.set("side", "old");
      const oldBlameRes = await fetch(oldBlameUrl);
      assert.equal(oldBlameRes.status, 200);
      await oldBlameRes.json();
      assert.deepEqual(providerCalls[1], { path: "f.txt", cl: "default", side: "old" });

      const baseBlameUrl = new URL(server.url);
      baseBlameUrl.pathname = "/blame";
      baseBlameUrl.searchParams.set("path", "f.txt");
      baseBlameUrl.searchParams.set("cl", "default");
      baseBlameUrl.searchParams.set("side", "base");
      const baseBlameRes = await fetch(baseBlameUrl);
      assert.equal(baseBlameRes.status, 200);
      await baseBlameRes.json();
      assert.deepEqual(providerCalls[2], { path: "f.txt", cl: "default", side: "base" });
    } finally {
      await server.close();
    }
  });

  it("exposes /healthz as a tokenless payload and gates non-public routes without CORS", async () => {
    const server = await startVdiffServer(() => records);
    try {
      const healthUrl = new URL(server.url);
      healthUrl.pathname = "/healthz";
      const healthRes = await fetch(healthUrl);
      assert.equal(healthRes.status, 200);
      assert.equal(healthRes.headers.get("cache-control"), "no-store");
      assert.equal(healthRes.headers.get("access-control-allow-origin"), null);
      assert.deepEqual(await healthRes.json(), { ok: true });

      const guardedUrl = new URL(server.url);
      guardedUrl.pathname = "/data";
      guardedUrl.searchParams.delete("token");
      const guardedRes = await fetch(guardedUrl);
      assert.equal(guardedRes.status, 403, "non-public endpoints are token-gated");
      assert.equal(guardedRes.headers.get("cache-control"), "no-store");
      assert.equal(guardedRes.headers.get("access-control-allow-origin"), null);
    } finally {
      await server.close();
    }
  });

  it("does not expose /perf until perf is enabled", async () => {
    const server = await startVdiffServer(() => records);
    try {
      const url = new URL(server.url);
      url.pathname = "/perf";
      const res = await fetch(url);
      assert.equal(res.status, 404, "/perf is absent until perf is enabled");
    } finally {
      await server.close();
    }
  });

  it("surfaces perf batches only when perf is enabled and token-gated", async () => {
    const server = await startVdiffServer(() => records, undefined, { perf: true });
    try {
      const disabledUrl = new URL(server.url);
      disabledUrl.pathname = "/perf";
      disabledUrl.searchParams.delete("token");
      const disabledRes = await fetch(disabledUrl);
      assert.equal(disabledRes.status, 403, "/perf is token-gated when enabled");

      const perfUrl = new URL(server.url);
      perfUrl.pathname = "/perf";
      const deniedUrl = new URL(perfUrl);
      deniedUrl.searchParams.delete("token");
      const deniedRes = await fetch(deniedUrl, {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ events: [{ name: "client:load", source: "client", payload: { path: "f.txt" } }] }),
      });
      assert.equal(deniedRes.status, 403, "/perf POSTs are token-gated");

      const acceptedRes = await fetch(perfUrl, {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ events: [{ name: "client:load", source: "client", payload: { path: "f.txt" } }] }),
      });
      assert.equal(acceptedRes.status, 200, "/perf accepts client perf batches");

      const readRes = await fetch(perfUrl);
      assert.equal(readRes.status, 200, "/perf exposes recorded perf events");
      type AssertionContract5 = { ok: boolean; data: Array<JsonObject> };
const payload = /* SAFETY: asserted as AssertionContract5. */ await readRes.json() as AssertionContract5;
      assert.equal(payload.ok, true);
      assert.ok(payload.data.some((event) => event.name === "client:load" && event.source === "client"), "GET /perf exposes the posted client perf event");
    } finally {
      await server.close();
    }
  });

  it("maps target-side blame to the rendered new content by default", () => {
    const record: VdiffRecord = { kind: "file", path: "f.txt", oldContent: "before", newContent: "after" };
    assert.equal(selectBlameContent(record, "target"), "after");
    assert.equal(selectBlameContent(record, "old"), "before");
    assert.equal(selectBlameContent(record, "base"), "before");
    assert.equal(selectBlameContent(record, "new"), "after");
    assert.equal(selectBlameContent(record, "current"), "after");
    assert.equal(selectBlameContent(record, "worktree"), "after");
  });

  it("keeps lazy blame available for stream preview workers", () => {
    const source = readFileSync(vdiffProviderSourcePath, "utf8");

    assert.match(
      source,
      /const getBlame = committedPreviewMode\s*\?\s*undefined\s*:\s*async/,
      "stream previews provide /blame from their lazily loaded target-side file content",
    );
  });

  it("treats worker readiness timeout as a failure result that never claims the window opened", () => {
    const source = readFileSync(vdiffCommandSourcePath, "utf8");

    assert.match(source, /readiness.*timeout|timeout.*readiness|worker.*timeout|timeout.*worker/i);
    assert.doesNotMatch(source, /windowResult\([^)]*seed\.length/);
  });
});

describe("vdiff server source endpoints", () => {
  const sources = [
    { id: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", label: "commit one" },
    { id: "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb", label: "commit two" },
  ];
  async function withServer(fn: (base: URL) => Promise<void>): Promise<void> {
    const server = await startVdiffServer(() => records, undefined, {
      getSources: () => sources,
      getSource: (id: string) => {
        return lookupSourceBundle(id);
      },
    });
    try {
      await fn(new URL(server.url));
    } finally {
      await server.close();
    }
  }

  it("lists selectable sources with {id,label} from the provider", async () => {
    await withServer(async (base) => {
      const url = new URL(base.toString());
      url.pathname = "/sources";
      const res = await fetch(url);
      assert.equal(res.status, 200);
      type AssertionContract6 = { ok: boolean; data: Array<{ id: string; label: string }> };
const body = /* SAFETY: asserted as AssertionContract6. */ (await res.json()) as AssertionContract6;
      assert.equal(body.ok, true);
      assert.ok(Array.isArray(body.data));
      assert.ok(body.data.length >= 1);
      assert.equal(body.data[0].id, sources[0].id);
      assert.equal(body.data[0].label, sources[0].label);
    });
  });

  it("serves a per-source bundle for a valid id", async () => {
    await withServer(async (base) => {
      const url = new URL(base.toString());
      url.pathname = "/source";
      url.searchParams.set("id", sources[0].id);
      const res = await fetch(url);
      assert.equal(res.status, 200);
      type AssertionContract7 = { ok: boolean; data: VdiffRecord[] };
const body = /* SAFETY: asserted as AssertionContract7. */ (await res.json()) as AssertionContract7;
      assert.equal(body.ok, true);
      assert.deepEqual(body.data, lookupSourceBundle(sources[0].id));
    });
  });

  it("rejects an unknown/invalid source id with a safe error envelope", async () => {
    await withServer(async (base) => {
      const url = new URL(base.toString());
      url.pathname = "/source";
      url.searchParams.set("id", "not-a-real-sha");
      const res = await fetch(url);
      assert.equal(res.status, 200);
      type AssertionContract8 = { ok: boolean; error?: string };
const body = /* SAFETY: asserted as AssertionContract8. */ (await res.json()) as AssertionContract8;
      assert.equal(body.ok, false);
      assert.equal(runtimeTypeName(body.error), "string");
    });
  });
});

describe("vdiff server layout persistence", () => {
  it("persists collapse + width layout under the state dir and restores it on next start", async () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), "vdiff-layout-"));
    try {
      const first = await startVdiffServer(() => records, undefined, { layoutDir: dir });
      type PostedValueContract = { ok: boolean; data: { histCollapsed: boolean; filesCollapsed: boolean; histW: number; filesW: number } };
let posted: PostedValueContract;
      try {
        const postUrl = new URL(first.url);
        postUrl.pathname = "/layout";
        const post = await fetch(postUrl, {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ histCollapsed: true, filesCollapsed: false, histW: 180, filesW: 300 }),
        });
        assert.equal(post.status, 200);
        type AssertionContract9 = { ok: boolean; data: { histCollapsed: boolean; filesCollapsed: boolean; histW: number; filesW: number } };
posted = /* SAFETY: asserted as AssertionContract9. */ (await post.json()) as AssertionContract9;
        assert.equal(posted.ok, true);
        assert.equal(posted.data.histCollapsed, true);
      } finally {
        await first.close();
      }

      const second = await startVdiffServer(() => records, undefined, { layoutDir: dir });
      try {
        const getUrl = new URL(second.url);
        getUrl.pathname = "/layout";
        const res = await fetch(getUrl);
        assert.equal(res.status, 200);
        type AssertionContract10 = { ok: boolean; data: { histCollapsed: boolean; filesCollapsed: boolean; histW: number; filesW: number } };
const body = /* SAFETY: asserted as AssertionContract10. */ (await res.json()) as AssertionContract10;
        assert.equal(body.ok, true);
        assert.equal(body.data.histCollapsed, true);
        assert.equal(body.data.filesCollapsed, false);
        assert.equal(body.data.histW, 180);
        assert.equal(body.data.filesW, 300);
      } finally {
        await second.close();
      }
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("clamps out-of-range widths and ignores unknown keys on write", async () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), "vdiff-layout-"));
    try {
      const server = await startVdiffServer(() => records, undefined, { layoutDir: dir });
      try {
        const postUrl = new URL(server.url);
        postUrl.pathname = "/layout";
        const post = await fetch(postUrl, {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ histW: 5, filesW: 99999, bogus: "x" }),
        });
        assert.equal(post.status, 200);
        type AssertionContract11 = { ok: boolean; data: JsonObject };
const body = /* SAFETY: asserted as AssertionContract11. */ (await post.json()) as AssertionContract11;
        assert.equal(body.ok, true);
        assert.ok((/* SAFETY: asserted as number. */ body.data.histW as number) >= 130, "narrow width is clamped to the minimum");
        assert.ok((/* SAFETY: asserted as number. */ body.data.filesW as number) <= 520, "wide width is clamped to the maximum");
        assert.equal("bogus" in body.data, false, "unknown keys are dropped");
      } finally {
        await server.close();
      }
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });
});
