// sd conflicts / sd resolve — the first-class surface for carried conflicts.
// `sd conflicts` reads the structured conflicts store; `sd resolve` clears a
// conflict once the user has reconciled the file.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();

/** Produce a single edit/edit carried conflict on conf.txt and stay on the stream. */
async function makeConflict(r: TestRepo): Promise<void> {
  await r.runSd(["stream", "feature-x"]);
  await r.open("edit", ["base.txt"], { content: "L1\nSTREAM\n" });
  assert.equal((await r.runSd(["submit", "-d", "stream edit"])).status, 0);

  await r.runSd(["stream", "default"]);
  await r.open("edit", ["conf.txt"], { content: "BASE-CHANGED\n" });
  assert.equal((await r.runSd(["submit", "-d", "main edit"])).status, 0);

  await r.runSd(["stream", "feature-x"]);
  fs.writeFileSync(path.join(r.cwd, "conf.txt"), "PENDING\n");
  const pull = await r.runSdRaw(["pull"]);
  assert.equal(pull.status, 0, pull.stderr);
}

describe("sd conflicts", () => {
  it("lists the structured carried conflicts as JSON", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"]] });
    try {
      await makeConflict(r);
      const out = await r.runSdRaw(["conflicts"]);
      assert.equal(out.status, 0, out.stderr);
      const js = JSON.parse(out.stdout) as {
        ok: boolean;
        command: string;
        data: Array<{
          path?: string;
          cls?: string[];
          currentRef?: string | null;
          otherRef?: string | null;
          base?: string | null;
          ours?: string | null;
          theirs?: string | null;
        }>;
      };
      const state = JSON.parse(fs.readFileSync(path.join(r.workspaceWorktreeDir(), "conflicts.json"), "utf8")) as {
        conflicts: Array<{ path?: string; base?: string | null; ours?: string | null; theirs?: string | null }>;
      };
      const stored = state.conflicts.find((c) => c.path === "conf.txt");
      assert.ok(stored, "real pull persisted the carried conflict sidecar record");
      assert.notEqual(stored!.ours, null, "sidecar stores our side");
      assert.notEqual(stored!.theirs, null, "sidecar stores their side");
      assert.equal(js.ok, true);
      assert.equal(js.command, "conflicts");
      const rec = js.data.find((d) => d.path === "conf.txt");
      assert.ok(rec, "conf.txt is listed as a conflict");
      assert.deepEqual(rec!.cls, ["default"]);
      // The command emits the structured sides as base64 bytes (the triple), not
      // just presence booleans, so an agent can read the conflict as data.
      assert.equal(rec!.ours, stored!.ours, "our side is emitted as the sidecar's exact base64 bytes");
      assert.equal(rec!.theirs, stored!.theirs, "their side is emitted as the sidecar's exact base64 bytes");
      assert.ok(rec!.ours && Buffer.from(rec!.ours, "base64").length > 0, "our side decodes to real bytes");
    } finally {
      r.destroy();
    }
  });

  it("reports every owning changelist of a chunk-split conflicted file, not just the first seen", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["m.txt", "a\nb\nc\nd\ne\n", "c1"], ["other.txt", "x\n", "c2"]] });
    try {
      // Stream with a disjoint commit.
      await r.runSd(["stream", "feature-x"]);
      await r.open("edit", ["other.txt"], { content: "x2\n" });
      assert.equal((await r.runSd(["submit", "-d", "stream edit"])).status, 0);

      // Default changes m.txt's first line (will conflict with our line-1 edit).
      await r.runSd(["stream", "default"]);
      await r.open("edit", ["m.txt"], { content: "MAIN1\nb\nc\nd\ne\n" });
      assert.equal((await r.runSd(["submit", "-d", "main edit"])).status, 0);

      // Back on the stream: edit two regions of m.txt and split them across CLs.
      await r.runSd(["stream", "feature-x"]);
      fs.writeFileSync(path.join(r.cwd, "m.txt"), "MINE1\nb\nc\nd\nE\n");
      assert.equal((await r.runSd(["change", "feat"])).status, 0);
      assert.equal((await r.runSd(["chunk", "-c", "feat", "m.txt:5-5"])).status, 0);

      assert.equal((await r.runSdRaw(["pull"])).status, 0);
      const state = JSON.parse(fs.readFileSync(path.join(r.workspaceWorktreeDir(), "conflicts.json"), "utf8")) as {
        conflicts: Array<{ path?: string; cls?: string[] }>;
      };
      const stored = state.conflicts.find((c) => c.path === "m.txt");
      assert.ok(stored, "real pull persisted the chunk-split conflict");
      assert.ok(stored!.cls?.includes("default"), "sidecar records the default owner");
      assert.ok(stored!.cls?.includes("feat"), "sidecar records the feat owner");

      const js = JSON.parse((await r.runSdRaw(["conflicts"])).stdout) as {
        data: Array<{ path?: string; cls?: string[] }>;
      };
      const rec = js.data.find((d) => d.path === "m.txt");
      assert.ok(rec, "m.txt is listed as a conflict");
      const owners = rec!.cls ?? [];
      assert.ok(owners.includes("default"), `default owner reported: ${JSON.stringify(rec)}`);
      assert.ok(owners.includes("feat"), `feat owner reported: ${JSON.stringify(rec)}`);
    } finally {
      r.destroy();
    }
  });

});

describe("sd status / sd opened surface carried conflicts", () => {
  it("sd status flags a carried conflict inline and counts it in the summary", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"]] });
    try {
      await makeConflict(r);
      const out = await r.runSdRaw(["status"]);
      assert.equal(out.status, 0, out.stderr);
      const js = JSON.parse(out.stdout) as {
        data: {
          summary: { conflicts?: number };
          conflicts: Array<{ path: string; cls: string[] }>;
        };
      };
      const summary = js.data.summary;
      assert.ok(summary, "status summary present");
      assert.equal(summary!.conflicts, 1, "summary counts the carried conflict");
      const rec = js.data.conflicts.find((c) => c.path === "conf.txt");
      assert.ok(rec, "conf.txt surfaced as a conflict record in sd status");
      assert.deepEqual(rec!.cls, ["default"], "owning changelist reported");
    } finally {
      r.destroy();
    }
  });

  it("sd opened flags a carried conflict inline", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"]] });
    try {
      await makeConflict(r);
      const out = await r.runSdRaw(["opened"]);
      assert.equal(out.status, 0, out.stderr);
      const js = JSON.parse(out.stdout) as {
        data: { conflicts: Array<{ path: string; cls: string[] }> };
      };
      const rec = js.data.conflicts.find((c) => c.path === "conf.txt");
      assert.ok(rec, "conf.txt surfaced as a conflict record in sd opened");
      assert.deepEqual(rec!.cls, ["default"], "owning changelist reported");
    } finally {
      r.destroy();
    }
  });

  it("sd status is not clean while a carried conflict outlives its opened entry", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"]] });
    try {
      await makeConflict(r);
      // Resolve the file content back to HEAD by hand, but do NOT run `sd resolve`.
      // Auto-discovery drops conf.txt from pending (it now matches HEAD), yet the
      // carried conflict record remains until `sd resolve`.
      const headContent = r.runGit(["show", "HEAD:conf.txt"]).stdout;
      fs.writeFileSync(path.join(r.cwd, "conf.txt"), headContent);

      const js = JSON.parse((await r.runSdRaw(["status"])).stdout) as {
        data: {
          summary: { clean?: boolean; conflicts?: number };
          conflicts: Array<{ path: string; cls: string[] }>;
        };
      };
      const summary = js.data.summary;
      assert.ok(summary, "status summary present");
      assert.equal(summary!.conflicts, 1, "carried conflict still recorded");
      assert.equal(summary!.clean, false, "an unresolved carried conflict means the tree is not clean");
      assert.ok(
        js.data.conflicts.find((c) => c.path === "conf.txt"),
        "conf.txt still surfaced as a conflict",
      );
    } finally {
      r.destroy();
    }
  });

  it("sd opened -c <cl> surfaces a conflict under the CL it was reopened into, not its stale owner", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"]] });
    try {
      await makeConflict(r);
      // Move the conflicted file into a new changelist after the conflict was
      // recorded. The stored owner (default) is now stale; the live owner is feat.
      assert.equal((await r.runSd(["change", "feat"])).status, 0);
      assert.equal((await r.runSd(["reopen", "-c", "feat", "conf.txt"])).status, 0);

      const scoped = JSON.parse((await r.runSdRaw(["opened", "-c", "feat"])).stdout) as {
        data: { conflicts: Array<{ path: string; cls: string[] }> };
      };
      const rec = scoped.data.conflicts.find((c) => c.path === "conf.txt");
      assert.ok(rec, "conflict surfaced under its live owning CL feat");

      const status = JSON.parse((await r.runSdRaw(["status"])).stdout) as {
        data: { conflicts: Array<{ path: string; cls: string[] }> };
      };
      const srec = status.data.conflicts.find((c) => c.path === "conf.txt");
      assert.ok(srec, "status surfaces the conflict");
      assert.deepEqual(srec!.cls, ["feat"], "status reports the live owning CL, not the stale one");
    } finally {
      r.destroy();
    }
  });
});

describe("sd submit refuses carried conflicts", () => {
  it("refuses to submit a file whose worktree still holds conflict markers", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"]] });
    try {
      await makeConflict(r);
      // conf.txt is on feature-x with markers, owned by default CL.
      const headBefore = r.runGit(["rev-parse", "HEAD"]).stdout.trim();
      const res = await r.runSdRaw(["submit", "-d", "should be refused"]);
      assert.notEqual(res.status, 0, "submit must fail while a carried conflict is unresolved");
      assert.match(JSON.parse(res.stdout).error, /conflict|resolve/i);

      // The commit must NOT have happened: HEAD is unchanged and the conflict
      // remains, so no `<<<<<<<` marker text was ever written into history.
      assert.equal(r.runGit(["rev-parse", "HEAD"]).stdout.trim(), headBefore, "HEAD did not advance");
      const conflicts = JSON.parse((await r.runSdRaw(["conflicts"])).stdout) as { data: unknown[] };
      assert.notEqual(conflicts.data.length, 0, "the conflict is still recorded");
    } finally {
      r.destroy();
    }
  });

  it("refuses to submit a hand-resolved file until sd resolve clears the record", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"]] });
    try {
      await makeConflict(r);
      // User edits the markers away but forgets `sd resolve`, so the structured
      // conflict record still exists. Submit must not silently finalize and
      // orphan that record.
      fs.writeFileSync(path.join(r.cwd, "conf.txt"), "HANDFIXED\n");
      const res = await r.runSdRaw(["submit", "-d", "hand resolved but not sd resolve"]);
      assert.notEqual(res.status, 0, "submit must fail while the conflict record survives");
      assert.match(JSON.parse(res.stdout).error, /conflict|resolve/i);
    } finally {
      r.destroy();
    }
  });

  it("submits normally once sd resolve has cleared the conflict", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"]] });
    try {
      await makeConflict(r);
      fs.writeFileSync(path.join(r.cwd, "conf.txt"), "RESOLVED\n");
      assert.equal((await r.runSdRaw(["resolve", "conf.txt"])).status, 0);

      const res = await r.runSdRaw(["submit", "-d", "resolved then submitted"]);
      assert.equal(res.status, 0, res.stderr);
      assert.equal(r.runGit(["show", "HEAD:conf.txt"]).stdout, "RESOLVED\n", "the resolved bytes are committed");
    } finally {
      r.destroy();
    }
  });
});

describe("sd pack / sd shelve refuse carried conflicts", () => {
  it("sd pack refuses a CL holding an unresolved carried conflict", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"]] });
    try {
      await makeConflict(r);
      const res = await r.runSdRaw(["pack", "default", "-o", path.join(r.cwd, "out.dpk")]);
      assert.notEqual(res.status, 0, "pack must refuse while a carried conflict is unresolved");
      const env = JSON.parse(res.stdout) as { error: string; hint?: string };
      assert.match(env.error, /cannot pack/i, "error names the pack operation the user ran");
      assert.match(env.error, /conf\.txt/, "error names the conflicted file");
      assert.match(`${env.error} ${env.hint ?? ""}`, /sd resolve/, "next step points at sd resolve");
      assert.equal(fs.existsSync(path.join(r.cwd, "out.dpk")), false, "no artifact was written");
    } finally {
      r.destroy();
    }
  });

  it("sd shelve refuses a CL holding an unresolved carried conflict", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"]] });
    try {
      await makeConflict(r);
      const res = await r.runSdRaw(["shelve"]);
      assert.notEqual(res.status, 0, "shelve must refuse while a carried conflict is unresolved");
      const env = JSON.parse(res.stdout) as { error: string; hint?: string };
      assert.match(env.error, /cannot shelve/i, "error names the shelve operation the user ran, not pack");
      assert.doesNotMatch(env.error, /cannot pack/i, "shelve error must not say pack");
      assert.match(`${env.error} ${env.hint ?? ""}`, /sd resolve/, "next step points at sd resolve");
    } finally {
      r.destroy();
    }
  });

  it("sd pack succeeds once sd resolve has cleared the conflict", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"]] });
    try {
      await makeConflict(r);
      fs.writeFileSync(path.join(r.cwd, "conf.txt"), "RESOLVED\n");
      assert.equal((await r.runSdRaw(["resolve", "conf.txt"])).status, 0);
      const out = path.join(r.cwd, "out.dpk");
      const res = await r.runSdRaw(["pack", "default", "-o", out]);
      assert.equal(res.status, 0, res.stderr);
      assert.equal(fs.existsSync(out), true, "artifact written after resolve");
    } finally {
      r.destroy();
    }
  });
});

describe("sd resolve", () => {
  it("clears a conflict once the user has removed the markers", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"]] });
    try {
      await makeConflict(r);
      // The user reconciles the file by hand (removes the markers).
      fs.writeFileSync(path.join(r.cwd, "conf.txt"), "RESOLVED\n");

      const res = await r.runSdRaw(["resolve", "conf.txt"]);
      assert.equal(res.status, 0, res.stderr);

      const conflicts = JSON.parse((await r.runSdRaw(["conflicts"])).stdout) as { data: unknown[] };
      assert.deepEqual(conflicts.data, [], "the conflict is cleared after resolve");
    } finally {
      r.destroy();
    }
  });

  it("refuses to resolve a file that still contains conflict markers", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"]] });
    try {
      await makeConflict(r);
      const res = await r.runSdRaw(["resolve", "conf.txt"]);
      assert.notEqual(res.status, 0, "resolving an unresolved file must fail");
      assert.match(JSON.parse(res.stdout).error, /marker/i);
    } finally {
      r.destroy();
    }
  });

  it("errors when the path has no recorded conflict", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      const res = await r.runSdRaw(["resolve", "a.txt"]);
      assert.notEqual(res.status, 0);
      assert.match(JSON.parse(res.stdout).error, /no carried conflict|no conflict/i);
    } finally {
      r.destroy();
    }
  });
});
