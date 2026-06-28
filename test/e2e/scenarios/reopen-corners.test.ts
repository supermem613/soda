// E2E scenarios for sd reopen — moving opened files between pending CLs.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();

describe("reopen / basic", () => {
  it("moves a file from default CL into a numbered CL", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      await r.open("edit", ["a.txt"]); // default CL
      const sideCl = await r.newCl("side");
      const move = await r.runSd(["reopen", "-c", sideCl, "a.txt"]);
      assert.equal(move.status, 0, move.stderr);

      const sideListing = await r.runSd(["opened", "-c", sideCl]);
      assert.match(sideListing.stdout, /a\.txt/, "a.txt should be in sideCl");

      const defaultListing = await r.runSd(["opened", "-c", "default"]);
      assert.doesNotMatch(defaultListing.stdout, /a\.txt/, "a.txt should no longer be in default");

      const all = (await r.runSd(["opened", "-a"])).stdout;
      const matches = (all.match(/a\.txt/g) ?? []).length;
      assert.equal(matches, 1, `reopen left ${matches} entries for a.txt — expected 1`);
    } finally {
      r.destroy();
    }
  });

  it("no-ops when target CL is the file's current CL", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const sideCl = await r.newCl("side");
      await r.open("edit", ["a.txt"], { cl: sideCl });
      const move = await r.runSd(["reopen", "-c", sideCl, "a.txt"]);
      assert.equal(move.status, 0, `reopen-to-same-CL must succeed: ${move.stderr}`);
      assert.match(move.stdout, /already in change/i);

      const all = (await r.runSd(["opened", "-a"])).stdout;
      const matches = (all.match(/a\.txt/g) ?? []).length;
      assert.equal(matches, 1, "no-op reopen must not duplicate entries");
    } finally {
      r.destroy();
    }
  });

  it("moves into the default CL when -c default is used", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const sideCl = await r.newCl("side");
      await r.open("edit", ["a.txt"], { cl: sideCl });
      const move = await r.runSd(["reopen", "-c", "default", "a.txt"]);
      assert.equal(move.status, 0, move.stderr);
      assert.match((await r.runSd(["opened"])).stdout, /a\.txt/);
    } finally {
      r.destroy();
    }
  });

  it("moves multiple files in one call", { skip: skipAll }, async () => {
    const r = new TestRepo({
      seed: [
        ["a.txt", "a\n", "c1"],
        ["b.txt", "b\n", "c2"],
      ],
    });
    try {
      await r.open("edit", ["a.txt", "b.txt"]);
      const sideCl = await r.newCl("side");
      const move = await r.runSd(["reopen", "-c", sideCl, "a.txt", "b.txt"]);
      assert.equal(move.status, 0, move.stderr);
      const sideOut = (await r.runSd(["opened", "-c", sideCl])).stdout;
      assert.match(sideOut, /a\.txt/);
      assert.match(sideOut, /b\.txt/);
    } finally {
      r.destroy();
    }
  });
});

describe("reopen / errors", () => {
  it("refuses without -c", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      await r.open("edit", ["a.txt"]);
      const out = await r.runSd(["reopen", "a.txt"]);
      assert.notEqual(out.status, 0, "reopen without -c must fail");
      assert.match(out.stderr + out.stdout, /usage|changelist|reopen/i);
    } finally {
      r.destroy();
    }
  });

  it("refuses when file is not opened", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const cl = await r.newCl("side");
      const out = await r.runSd(["reopen", "-c", cl, "a.txt"]);
      assert.notEqual(out.status, 0);
      assert.match(out.stderr + out.stdout, /not opened/i);
    } finally {
      r.destroy();
    }
  });
});
