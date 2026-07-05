import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { perfTogglePath, readPerfToggle, writePerfToggle } from "../../src/dev/perfToggle.js";

describe("perf toggle", () => {
  it("round-trips through the marker file", () => {
    const tmp = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-perf-toggle-")));
    fs.mkdirSync(path.join(tmp, ".git"));
    const repoRoot = tmp;
    try {
      assert.equal(readPerfToggle(repoRoot), false);
      assert.equal(writePerfToggle(repoRoot, true), true);
      assert.equal(readPerfToggle(repoRoot), true);
      assert.equal(fs.existsSync(perfTogglePath(path.join(repoRoot, ".sd"))), true);
      assert.equal(writePerfToggle(repoRoot, false), false);
      assert.equal(readPerfToggle(repoRoot), false);
      assert.equal(fs.existsSync(perfTogglePath(path.join(repoRoot, ".sd"))), false);
    } finally {
      fs.rmSync(tmp, { recursive: true, force: true });
    }
  });
});
