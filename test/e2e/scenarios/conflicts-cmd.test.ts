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
function makeConflict(r: TestRepo): void {
  r.runSd(["stream", "feature-x"]);
  r.open("edit", ["base.txt"], { content: "L1\nSTREAM\n" });
  assert.equal(r.runSd(["submit", "-d", "stream edit"]).status, 0);

  r.runSd(["stream", "default"]);
  r.open("edit", ["conf.txt"], { content: "BASE-CHANGED\n" });
  assert.equal(r.runSd(["submit", "-d", "main edit"]).status, 0);

  r.runSd(["stream", "feature-x"]);
  fs.writeFileSync(path.join(r.cwd, "conf.txt"), "PENDING\n");
  const pull = r.runSdRaw(["pull"]);
  assert.equal(pull.status, 0, pull.stderr);
}

describe("sd conflicts", () => {
  it("lists the structured carried conflicts as JSON", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"]] });
    try {
      makeConflict(r);
      const out = r.runSdRaw(["conflicts"]);
      assert.equal(out.status, 0, out.stderr);
      const js = JSON.parse(out.stdout) as {
        ok: boolean;
        command: string;
        data: Array<{ path?: string; cl?: string; base?: boolean; ours?: boolean; theirs?: boolean }>;
      };
      assert.equal(js.ok, true);
      assert.equal(js.command, "conflicts");
      const rec = js.data.find((d) => d.path === "conf.txt");
      assert.ok(rec, "conf.txt is listed as a conflict");
      assert.equal(rec!.cl, "default");
      assert.equal(rec!.ours, true, "our side is present");
      assert.equal(rec!.theirs, true, "their side is present");
    } finally {
      r.destroy();
    }
  });

  it("reports every owning changelist of a chunk-split conflicted file, not just the first seen", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["m.txt", "a\nb\nc\nd\ne\n", "c1"], ["other.txt", "x\n", "c2"]] });
    try {
      // Stream with a disjoint commit.
      r.runSd(["stream", "feature-x"]);
      r.open("edit", ["other.txt"], { content: "x2\n" });
      assert.equal(r.runSd(["submit", "-d", "stream edit"]).status, 0);

      // Default changes m.txt's first line (will conflict with our line-1 edit).
      r.runSd(["stream", "default"]);
      r.open("edit", ["m.txt"], { content: "MAIN1\nb\nc\nd\ne\n" });
      assert.equal(r.runSd(["submit", "-d", "main edit"]).status, 0);

      // Back on the stream: edit two regions of m.txt and split them across CLs.
      r.runSd(["stream", "feature-x"]);
      fs.writeFileSync(path.join(r.cwd, "m.txt"), "MINE1\nb\nc\nd\nE\n");
      assert.equal(r.runSd(["change", "feat"]).status, 0);
      assert.equal(r.runSd(["chunk", "-c", "feat", "m.txt:5-5"]).status, 0);

      assert.equal(r.runSdRaw(["pull"]).status, 0);

      const js = JSON.parse(r.runSdRaw(["conflicts"]).stdout) as {
        data: Array<{ path?: string; cl?: string | string[] }>;
      };
      const rec = js.data.find((d) => d.path === "m.txt");
      assert.ok(rec, "m.txt is listed as a conflict");
      const owners = ([] as string[]).concat(rec!.cl ?? []);
      assert.ok(owners.includes("default"), `default owner reported: ${JSON.stringify(rec)}`);
      assert.ok(owners.includes("feat"), `feat owner reported: ${JSON.stringify(rec)}`);
    } finally {
      r.destroy();
    }
  });

  it("returns an empty list when there are no conflicts", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      const out = r.runSdRaw(["conflicts"]);
      assert.equal(out.status, 0, out.stderr);
      const js = JSON.parse(out.stdout) as { ok: boolean; command: string; data: unknown[] };
      assert.equal(js.ok, true);
      assert.equal(js.command, "conflicts");
      assert.deepEqual(js.data, []);
    } finally {
      r.destroy();
    }
  });
});

describe("sd resolve", () => {
  it("clears a conflict once the user has removed the markers", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"]] });
    try {
      makeConflict(r);
      // The user reconciles the file by hand (removes the markers).
      fs.writeFileSync(path.join(r.cwd, "conf.txt"), "RESOLVED\n");

      const res = r.runSdRaw(["resolve", "conf.txt"]);
      assert.equal(res.status, 0, res.stderr);

      const conflicts = JSON.parse(r.runSdRaw(["conflicts"]).stdout) as { data: unknown[] };
      assert.deepEqual(conflicts.data, [], "the conflict is cleared after resolve");
    } finally {
      r.destroy();
    }
  });

  it("refuses to resolve a file that still contains conflict markers", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"]] });
    try {
      makeConflict(r);
      const res = r.runSdRaw(["resolve", "conf.txt"]);
      assert.notEqual(res.status, 0, "resolving an unresolved file must fail");
      assert.match(JSON.parse(res.stdout).error, /marker/i);
    } finally {
      r.destroy();
    }
  });

  it("errors when the path has no recorded conflict", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      const res = r.runSdRaw(["resolve", "a.txt"]);
      assert.notEqual(res.status, 0);
      assert.match(JSON.parse(res.stdout).error, /no carried conflict|no conflict/i);
    } finally {
      r.destroy();
    }
  });
});
