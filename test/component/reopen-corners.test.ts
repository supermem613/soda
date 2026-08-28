// Component scenarios for sd assign — moving opened files between pending CLs.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo } from "./harness.js";

describe("assign / basic", () => {
  it("moves a file from default CL into a numbered CL", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      await r.open("edit", ["a.txt"]); // default CL
      const sideCl = await r.newCl("side");
      const move = await r.runSd(["assign", "-c", sideCl, "a.txt"]);
      assert.equal(move.status, 0, move.stderr);

      const sideListing = await r.runSd(["opened", "-c", sideCl]);
      assert.match(sideListing.stdout, /a\.txt/, "a.txt should be in sideCl");

      const defaultListing = await r.runSd(["opened", "-c", "default"]);
      assert.doesNotMatch(defaultListing.stdout, /a\.txt/, "a.txt should no longer be in default");

      const all = (await r.runSd(["opened", "-a"])).stdout;
      const matches = (all.match(/a\.txt/g) ?? []).length;
      assert.equal(matches, 1, `assign left ${matches} entries for a.txt — expected 1`);
    } finally {
      r.destroy();
    }
  });

  it("no-ops when target CL is the file's current CL", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const sideCl = await r.newCl("side");
      await r.open("edit", ["a.txt"], { cl: sideCl });
      const move = await r.runSd(["assign", "-c", sideCl, "a.txt"]);
      assert.equal(move.status, 0, `assign-to-same-CL must succeed: ${move.stderr}`);
      assert.match(move.stdout, /already in change/i);

      const all = (await r.runSd(["opened", "-a"])).stdout;
      const matches = (all.match(/a\.txt/g) ?? []).length;
      assert.equal(matches, 1, "no-op assign must not duplicate entries");
    } finally {
      r.destroy();
    }
  });

  it("moves into the default CL when -c default is used", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const sideCl = await r.newCl("side");
      await r.open("edit", ["a.txt"], { cl: sideCl });
      const move = await r.runSd(["assign", "-c", "default", "a.txt"]);
      assert.equal(move.status, 0, move.stderr);
      assert.match((await r.runSd(["opened"])).stdout, /a\.txt/);
    } finally {
      r.destroy();
    }
  });

  it("moves multiple files in one call", async () => {
    const r = new TestRepo({
      seed: [
        ["a.txt", "a\n", "c1"],
        ["b.txt", "b\n", "c2"],
      ],
    });
    try {
      await r.open("edit", ["a.txt", "b.txt"]);
      const sideCl = await r.newCl("side");
      const move = await r.runSd(["assign", "-c", sideCl, "a.txt", "b.txt"]);
      assert.equal(move.status, 0, move.stderr);
      const sideOut = (await r.runSd(["opened", "-c", sideCl])).stdout;
      assert.match(sideOut, /a\.txt/);
      assert.match(sideOut, /b\.txt/);
    } finally {
      r.destroy();
    }
  });

  it("prunes an emptied named CL after moving the last file out", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const source = await r.newCl("source");
      await r.open("edit", ["a.txt"], { cl: source, content: "A\n" });
      const target = await r.newCl("target");
      const move = await r.runSd(["assign", "-c", target, "a.txt"]);
      assert.equal(move.status, 0, move.stderr);

      const opened = /* SAFETY: asserted as { data: { changelists: Array<{ cl: string; files: Array<{ path: string }> }> }; }. */ JSON.parse((await r.runSd(["opened", "-a"])).stdout) as {
        data: { changelists: Array<{ cl: string; files: Array<{ path: string }> }> };
      };
      assert.equal(opened.data.changelists.some((c) => c.cl === source), false, "emptied source CL should be pruned");
      const targetCl = opened.data.changelists.find((c) => c.cl === target);
      assert.ok(targetCl?.files.some((f) => f.path === "a.txt"), "file should survive in target CL");
    } finally {
      r.destroy();
    }
  });
});

describe("assign / errors", () => {
  it("refuses without -c", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      await r.open("edit", ["a.txt"]);
      const out = await r.runSd(["assign", "a.txt"]);
      assert.notEqual(out.status, 0, "assign without -c must fail");
      assert.match(out.stderr + out.stdout, /usage|changelist|assign/i);
    } finally {
      r.destroy();
    }
  });

  it("refuses when file is not opened", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const cl = await r.newCl("side");
      const out = await r.runSd(["assign", "-c", cl, "a.txt"]);
      assert.notEqual(out.status, 0);
      assert.match(out.stderr + out.stdout, /not opened/i);
    } finally {
      r.destroy();
    }
  });
});
