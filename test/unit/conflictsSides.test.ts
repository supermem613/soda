import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { buildConflictsResult } from "../../src/commands/conflicts.js";
import { writeConflictsDirect } from "../../src/workspace/conflicts.js";
import { ensureRepoLayout } from "../../src/workspace/paths.js";
import type { CarryConflict } from "../../src/domain/types.js";
import type { JsonObject } from "../../src/domain/json.js";

function tmpWorkspace(): string {
  return fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "sd-conf-sides-")));
}

const BASE = Buffer.from("orig\n").toString("base64");
const OURS = Buffer.from("OURS\n").toString("base64");

function sampleConflict(): CarryConflict {
  return {
    path: "conf.txt",
    cls: ["default"],
    base: BASE,
    ours: OURS,
    theirs: null,
    createdAt: "2026-01-01T00:00:00.000Z",
    origin: "branch-divergence",
    tripleHash: "h",
    currentRef: { ref: "feature-b", name: "stream feature-b", kind: "stream", location: "local", current: true, commit: "1" },
    otherRef: { ref: "origin/main", name: "origin/main", kind: "remote-branch", location: "remote", current: false, commit: "2" },
  };
}

describe("sd conflicts — structured sides in JSON", () => {
  it("emits each side as base64 bytes (null when absent) and names both ref identities", () => {
    const dir = tmpWorkspace();
    try {
      ensureRepoLayout(dir, "wt");
      writeConflictsDirect(dir, "wt", { version: 2, conflicts: [sampleConflict()] });

      const rs = buildConflictsResult(dir, "wt");
      const data = /* SAFETY: asserted as Array<JsonObject>. */ rs.data as Array<JsonObject>;
      const rec = data.find((r) => r.path === "conf.txt");
      assert.ok(rec, "a record for the conflicted path is emitted");

      // The full triple is available as data, not just presence booleans.
      assert.equal(rec!.base, BASE, "base side is emitted as base64 bytes");
      assert.equal(rec!.ours, OURS, "our side is emitted as base64 bytes");
      assert.equal(rec!.theirs, null, "an absent side is null, preserving presence info");

      // Both sides are named by identity so an agent knows what each side is.
      assert.equal(rec!.currentRef, "feature-b", "the current side's ref identity is named");
      assert.equal(rec!.otherRef, "origin/main", "the other side's ref identity is named");
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });
});
