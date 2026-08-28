import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { buildConflictsResult } from "../../src/commands/conflicts.js";
import { writeConflictsDirect } from "../../src/workspace/conflicts.js";
import { ensureRepoLayout } from "../../src/workspace/paths.js";
import { parseDiff3Markers } from "../../src/chunks/materialize3.js";
import { threeWayMergeBlob } from "../../src/merge/threeWayMerge.js";
import type { CarryConflict } from "../../src/domain/types.js";
import type { JsonObject } from "../../src/domain/json.js";
import { runtimeTypeName } from "../../src/domain/runtime-type.js";

const repoRoot = process.cwd();

function tmpWorkspace(): string {
  return fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "sd-conf-chunks-")));
}

const BASE = "top\nORIG\nmid\nORIG2\nbot\n";
const OURS = "top\nAAA\nmid\nXXX\nbot\n";
const THEIRS = "top\nBBB\nmid\nYYY\nbot\n";

function twoConflictRecord(decisions?: CarryConflict["decisions"]): CarryConflict {
  return {
    path: "conf.txt",
    cls: ["default"],
    base: Buffer.from(BASE).toString("base64"),
    ours: Buffer.from(OURS).toString("base64"),
    theirs: Buffer.from(THEIRS).toString("base64"),
    createdAt: "t",
    currentRef: { ref: "feature-b", name: "stream feature-b", kind: "stream", location: "local", current: true, commit: "1" },
    otherRef: { ref: "origin/main", name: "origin/main", kind: "remote-branch", location: "remote", current: false, commit: "2" },
    decisions,
  };
}

function recordsFor(rs: ReturnType<typeof buildConflictsResult>): Array<JsonObject> {
  return /* SAFETY: asserted as Array<JsonObject>. */ rs.data as Array<JsonObject>;
}

describe("sd conflicts -cs (per-conflict-region view)", () => {
  it("default output is unchanged (one record per file, whole-file sides)", () => {
    const dir = tmpWorkspace();
    try {
      ensureRepoLayout(dir, "wt");
      writeConflictsDirect(dir, "wt", { version: 3, conflicts: [twoConflictRecord()] });
      const recs = recordsFor(buildConflictsResult(dir, "wt"));
      assert.equal(recs.length, 1, "default emits one per-file record");
      assert.equal(recs[0].path, "conf.txt");
      assert.equal(recs[0].chunk, undefined, "no per-chunk fields by default");
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  it("emits one record per conflict region with its content-addressed id and per-chunk sides", () => {
    const dir = tmpWorkspace();
    try {
      ensureRepoLayout(dir, "wt");
      writeConflictsDirect(dir, "wt", { version: 3, conflicts: [twoConflictRecord()] });
      const recs = recordsFor(buildConflictsResult(dir, "wt", { repoRoot, chunks: true }));
      assert.equal(recs.length, 2, "two conflict regions -> two records");

      // Region ids match conflictId over the parsed region sides.
      const r = threeWayMergeBlob(repoRoot, Buffer.from(OURS), Buffer.from(BASE), Buffer.from(THEIRS), { diff3: true });
      const regions = parseDiff3Markers(r.bytes, r.markerSize).filter((x) => x.kind === "conflict");
      const ids = regions.map((x) => (/* SAFETY: asserted as { id: string }. */ x as { id: string }).id);

      assert.deepEqual(recs.map((x) => x.chunk).sort(), [...ids].sort(), "each record names a real region id");
      const first = recs.find((x) => x.chunk === ids[0])!;
      assert.equal(first.path, "conf.txt");
      assert.equal(first.currentRef, "feature-b");
      assert.equal(first.otherRef, "origin/main");
      assert.equal(Buffer.from(/* SAFETY: asserted as string. */ first.ours as string, "base64").toString(), "AAA\n", "the chunk's ours side");
      assert.equal(Buffer.from(/* SAFETY: asserted as string. */ first.theirs as string, "base64").toString(), "BBB\n", "the chunk's theirs side");
      assert.equal(first.status, "unresolved", "an undecided chunk is unresolved");
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  it("exposes unified current/incoming/base data and advice", () => {
    const dir = tmpWorkspace();
    try {
      ensureRepoLayout(dir, "wt");
      writeConflictsDirect(dir, "wt", { version: 3, conflicts: [twoConflictRecord()] });
      const recs = recordsFor(buildConflictsResult(dir, "wt", { repoRoot, chunks: true }));
      const first = recs[0];
      assert.equal(runtimeTypeName(first.base), "string", "chunk records expose base data");
      assert.equal(runtimeTypeName(first.current), "string", "chunk records expose current data");
      assert.equal(runtimeTypeName(first.incoming), "string", "chunk records expose incoming data");
      assert.ok(Array.isArray(first.advice), "chunk records expose advice");
      const adviceText = (/* SAFETY: asserted as string[]. */ first.advice as string[]).join(" ");
      assert.match(adviceText, /current|incoming|base/i, "advice mentions the unified roles");
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  it("reports a decided chunk as resolved with its accepted ref", () => {
    const dir = tmpWorkspace();
    try {
      ensureRepoLayout(dir, "wt");
      const r = threeWayMergeBlob(repoRoot, Buffer.from(OURS), Buffer.from(BASE), Buffer.from(THEIRS), { diff3: true });
      const firstId = /* SAFETY: asserted as { id: string }. */ parseDiff3Markers(r.bytes, r.markerSize).find((x) => x.kind === "conflict")! as { id: string };
      writeConflictsDirect(dir, "wt", {
        version: 3,
        conflicts: [twoConflictRecord({ [firstId.id]: { kind: "take-ref", ref: "ours" } })],
      });
      const recs = recordsFor(buildConflictsResult(dir, "wt", { repoRoot, chunks: true }));
      const decided = recs.find((x) => x.chunk === firstId.id)!;
      assert.equal(decided.status, "resolved", "a decided chunk is resolved");
      assert.equal(decided.accepted, "ours", "and names the accepted ref");
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });
});
