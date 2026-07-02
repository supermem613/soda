// E2E scenarios for `sd stream` — Phase A, slice 1. Streams are hidden,
// auto-named lines of work (jj bookmarks / Sapling stacks). This slice is
// workspace-only: it manages the .sd/streams.json registry and the current
// stream pointer. It does NOT yet move HEAD or rewire submit (slice 2).

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { fs } from "../../../src/platform/hostFs.js";
import path from "node:path";
import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();

interface StreamRecord {
  name: string;
  current: boolean;
}

async function streams(r: TestRepo): Promise<StreamRecord[]> {
  const out = await r.runSdRaw(["stream"]);
  assert.equal(out.status, 0, out.stderr);
  const payload = JSON.parse(out.stdout) as { command: string; data: StreamRecord[] };
  assert.equal(payload.command, "stream");
  return payload.data;
}

describe("stream / list", () => {
  it("lists a default stream marked current on a fresh repo", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      const list = await streams(r);
      const def = list.find((s) => s.name === "default");
      assert.ok(def, "a default stream exists");
      assert.equal(def!.current, true, "default is the current stream on a fresh repo");
    } finally {
      r.destroy();
    }
  });

  it("repairs a missing current stream binding before listing", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      const p = path.join(r.cwd, ".sd", "streams.json");
      fs.mkdirSync(path.dirname(p), { recursive: true });
      fs.writeFileSync(
        p,
        JSON.stringify(
          {
            schemaVersion: 3,
            streams: {
              default: { name: "default", createdAt: "1970-01-01T00:00:00.000Z" },
            },
            current: {},
          },
          null,
          2,
        ) + "\n",
      );

      const list = await streams(r);
      const def = list.find((s) => s.name === "default");
      assert.ok(def, "a default stream exists after repair");
      assert.equal(def!.current, true, "the repaired current binding points at default");
    } finally {
      r.destroy();
    }
  });
});

describe("stream / git anchoring (slice 2)", () => {
  it("switching to a named stream detaches HEAD at refs/sd/streams/<name> = current commit", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      const before = r.runGit(["rev-parse", "HEAD"]).stdout.trim();
      const sw = await r.runSd(["stream", "feature-x"]);
      assert.equal(sw.status, 0, sw.stderr);

      assert.equal(
        r.runGit(["rev-parse", "refs/sd/streams/feature-x"]).stdout.trim(),
        before,
        "stream ref points at the commit we forked from",
      );
      assert.equal(r.runGit(["rev-parse", "HEAD"]).stdout.trim(), before, "HEAD at the same commit");
      assert.notEqual(
        r.runGit(["symbolic-ref", "-q", "HEAD"]).status,
        0,
        "HEAD is detached on a named stream",
      );
    } finally {
      r.destroy();
    }
  });

  it("switching back to default reattaches HEAD to the base branch", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      const branch = r.runGit(["symbolic-ref", "--short", "HEAD"]).stdout.trim();
      await r.runSd(["stream", "feature-x"]);
      const back = await r.runSd(["stream", "default"]);
      assert.equal(back.status, 0, back.stderr);
      assert.equal(
        r.runGit(["symbolic-ref", "--short", "HEAD"]).stdout.trim(),
        branch,
        "HEAD reattached to the base branch",
      );
    } finally {
      r.destroy();
    }
  });

  it("submit on a named stream advances the stream ref, not the base branch", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      const baseBefore = r.runGit(["rev-parse", "refs/heads/main"]).stdout.trim();
      await r.runSd(["stream", "feature-x"]);
      await r.open("edit", ["a.txt"], { content: "a changed\n" });
      const sub = await r.runSd(["submit", "-d", "work on stream"]);
      assert.equal(sub.status, 0, sub.stderr);

      const streamTip = r.runGit(["rev-parse", "refs/sd/streams/feature-x"]).stdout.trim();
      const headNow = r.runGit(["rev-parse", "HEAD"]).stdout.trim();
      assert.equal(headNow, streamTip, "HEAD advanced to the new stream commit");
      assert.notEqual(streamTip, baseBefore, "the stream advanced past its base");
      assert.equal(
        r.runGit(["rev-parse", "refs/heads/main"]).stdout.trim(),
        baseBefore,
        "the base branch is untouched",
      );
    } finally {
      r.destroy();
    }
  });

  it("refuses to switch to a different-tip stream while files are opened", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      // Advance feature-x to a tip ahead of main.
      await r.runSd(["stream", "feature-x"]);
      await r.open("edit", ["a.txt"], { content: "a on stream\n" });
      await r.runSd(["submit", "-d", "stream commit"]);
      await r.runSd(["stream", "default"]); // back to main (older tip)

      // Open a pending file on default, then try to switch to the ahead stream.
      await r.open("add", ["b.txt"], { content: "b\n" });
      const sw = await r.runSd(["stream", "feature-x"]);
      assert.notEqual(sw.status, 0, "switching streams with opened files must refuse");
      assert.match(sw.stderr + sw.stdout, /opened|pending|revert|submit/i);
      assert.equal(
        r.runGit(["symbolic-ref", "--short", "HEAD"]).stdout.trim(),
        "main",
        "HEAD did not move",
      );
      assert.ok(r.exists("b.txt"), "pending work preserved");
    } finally {
      r.destroy();
    }
  });

  it("allows starting a new stream while files are opened (no worktree move)", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      await r.open("edit", ["a.txt"], { content: "wip\n" });
      const sw = await r.runSd(["stream", "wip-stream"]);
      assert.equal(sw.status, 0, sw.stderr);
      assert.equal(r.readFile("a.txt"), "wip\n", "pending edit preserved across new-stream start");
    } finally {
      r.destroy();
    }
  });
});

describe("stream / create + switch", () => {
  it("creates a named stream and makes it current", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      const created = await r.runSd(["stream", "feature-x"]);
      assert.equal(created.status, 0, created.stderr);

      const list = await streams(r);
      const fx = list.find((s) => s.name === "feature-x");
      assert.ok(fx, "the new stream is listed");
      assert.equal(fx!.current, true, "the new stream is current");
      assert.equal(list.find((s) => s.name === "default")!.current, false, "default is no longer current");
    } finally {
      r.destroy();
    }
  });

  it("switching to an existing stream does not duplicate it", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      await r.runSd(["stream", "feature-x"]); // create + switch
      await r.runSd(["stream", "default"]); // switch back
      const back = await streams(r);
      assert.equal(back.find((s) => s.name === "default")!.current, true, "switched back to default");

      await r.runSd(["stream", "feature-x"]); // switch to existing
      const list = await streams(r);
      assert.equal(list.filter((s) => s.name === "feature-x").length, 1, "no duplicate stream entry");
      assert.equal(list.find((s) => s.name === "feature-x")!.current, true, "current again");
    } finally {
      r.destroy();
    }
  });
});

describe("stream / status awareness", () => {
  it("sd status reports the current stream when on a named stream", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      await r.runSd(["stream", "feature-x"]);
      const raw = await r.runSdRaw(["status"]);
      assert.equal(raw.status, 0, raw.stderr);
      const summary = (
        JSON.parse(raw.stdout) as {
          data: { summary: { stream?: string; identity?: string; streamIdentity?: string; attachedRef?: string | null } };
        }
      ).data.summary;
      assert.ok(summary, "status has a summary record");
      assert.equal(summary!.stream, "feature-x", "status JSON carries the current stream");
      assert.equal(summary!.identity, "feature-x", "status JSON exposes the stream as the primary identity");
      assert.equal(summary!.streamIdentity, "feature-x", "status JSON exposes the stream identity separately");
      assert.equal(summary!.attachedRef, null, "named streams do not render a branch identity as the primary identity");
    } finally {
      r.destroy();
    }
  });

  it("sd status refuses a legacy stream schema and points to doctor repair", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      const p = path.join(r.cwd, ".sd", "streams.json");
      fs.mkdirSync(path.dirname(p), { recursive: true });
      fs.writeFileSync(
        p,
        JSON.stringify(
          {
            version: 2,
            streams: {
              default: { name: "default", createdAt: "1970-01-01T00:00:00.000Z" },
            },
            bindings: {
              main: "default",
            },
          },
          null,
          2,
        ) + "\n",
      );

      const raw = await r.runSdRaw(["status"]);
      assert.notEqual(raw.status, 0, "status must fail until doctor migrates legacy stream state");
      const payload = JSON.parse(raw.stdout) as { error: string; hint?: string };
      assert.match(payload.error, /legacy schema version 2/);
      assert.match(payload.hint ?? "", /sd doctor streams --fix/);
    } finally {
      r.destroy();
    }
  });

  it("sd status refuses mixed stream schema markers and points to doctor repair", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      const p = path.join(r.cwd, ".sd", "streams.json");
      fs.mkdirSync(path.dirname(p), { recursive: true });
      fs.writeFileSync(
        p,
        JSON.stringify(
          {
            schemaVersion: 3,
            version: 2,
            streams: {
              default: { name: "default", createdAt: "1970-01-01T00:00:00.000Z" },
            },
            current: {
              main: "default",
            },
          },
          null,
          2,
        ) + "\n",
      );

      const raw = await r.runSdRaw(["status"]);
      assert.notEqual(raw.status, 0, "status must fail until doctor removes mixed stream state markers");
      const payload = JSON.parse(raw.stdout) as { error: string; hint?: string };
      assert.match(payload.error, /legacy schema version 2/);
      assert.match(payload.hint ?? "", /sd doctor streams --fix/);
    } finally {
      r.destroy();
    }
  });
});

describe("stream / delete", () => {
  it("deletes a named stream and removes its ref", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      await r.runSd(["stream", "feature-x"]);
      await r.runSd(["stream", "default"]); // switch away first
      const del = await r.runSd(["stream", "-d", "feature-x"]);
      assert.equal(del.status, 0, del.stderr);

      assert.notEqual(
        r.runGit(["rev-parse", "--verify", "refs/sd/streams/feature-x"]).status,
        0,
        "the stream ref is gone",
      );
      assert.ok(!(await streams(r)).some((s) => s.name === "feature-x"), "no longer listed");
    } finally {
      r.destroy();
    }
  });

  it("refuses to delete the current stream", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      await r.runSd(["stream", "feature-x"]); // current
      const del = await r.runSd(["stream", "-d", "feature-x"]);
      assert.notEqual(del.status, 0, "deleting the current stream must fail");
      assert.match(del.stderr + del.stdout, /current|switch/i);
    } finally {
      r.destroy();
    }
  });

  it("refuses to delete the default stream", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      const del = await r.runSd(["stream", "-d", "default"]);
      assert.notEqual(del.status, 0, "deleting default must fail");
    } finally {
      r.destroy();
    }
  });
});
