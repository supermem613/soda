import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { readConflicts, writeConflictsDirect } from "../../src/workspace/conflicts.js";
import { conflictsPath } from "../../src/workspace/paths.js";

function tmpWorkspace(): string {
  return fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "sd-conf-")));
}

describe("conflicts workspace store (versioned)", () => {
  it("defaults to an empty, version-stamped store when absent", () => {
    const dir = tmpWorkspace();
    try {
      const s = readConflicts(dir, "wt");
      assert.equal(s.version, 1);
      assert.deepEqual(s.conflicts, []);
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  it("round-trips a structured carry conflict with all three sides", () => {
    const dir = tmpWorkspace();
    try {
      writeConflictsDirect(dir, "wt", {
        version: 1,
        conflicts: [
          {
            path: "a.txt",
            cls: ["default"],
            base: "YmFzZQ==",
            ours: "b3Vycw==",
            theirs: "dGhlaXJz",
            createdAt: "2026-01-01T00:00:00.000Z",
          },
        ],
      });
      const read = readConflicts(dir, "wt");
      assert.equal(read.version, 1);
      assert.equal(read.conflicts.length, 1);
      assert.equal(read.conflicts[0].path, "a.txt");
      assert.equal(read.conflicts[0].base, "YmFzZQ==");
      assert.equal(read.conflicts[0].ours, "b3Vycw==");
      assert.equal(read.conflicts[0].theirs, "dGhlaXJz");
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  it("preserves a null side (add has no base; delete has no ours)", () => {
    const dir = tmpWorkspace();
    try {
      writeConflictsDirect(dir, "wt", {
        version: 1,
        conflicts: [{ path: "added.txt", cls: ["default"], base: null, ours: "bw==", theirs: "dA==", createdAt: "t" }],
      });
      const read = readConflicts(dir, "wt");
      assert.equal(read.conflicts[0].base, null);
      assert.equal(read.conflicts[0].ours, "bw==");
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  it("refuses a store written by a newer version instead of misreading it", () => {
    const dir = tmpWorkspace();
    try {
      const p = conflictsPath(dir, "wt");
      fs.mkdirSync(path.dirname(p), { recursive: true });
      fs.writeFileSync(p, JSON.stringify({ version: 2, conflicts: [] }));
      assert.throws(() => readConflicts(dir, "wt"), /version 2/);
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });
});
