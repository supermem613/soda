import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { SodaError } from "../../src/errors.js";
import {
  readResolutionCache,
  lookupResolution,
  recordResolution,
} from "../../src/workspace/resolutionCache.js";
import { resolutionCachePath } from "../../src/workspace/paths.js";
import { migratePersistentStore } from "../../src/workspace/persistentStores.js";
import type { JsonObject } from "../../src/domain/json.js";

function tmpWorkspace(): string {
  return fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "sd-rcache-")));
}

describe("resolution cache (content-addressed, versioned)", () => {
  it("reads empty when absent and misses an unknown triple", () => {
    const dir = tmpWorkspace();
    try {
      assert.deepEqual(readResolutionCache(dir), { version: 2, entries: {} });
      assert.equal(lookupResolution(dir, "deadbeef"), null);
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  it("round-trips a recorded resolution keyed by tripleHash", () => {
    const dir = tmpWorkspace();
    try {
      recordResolution(dir, "triple-1", {
        resolution: Buffer.from("AAA\n").toString("base64"),
        mode: "100644",
        provenance: "take-ref:feature-a",
        recordedAt: "2026-01-01T00:00:00.000Z",
      });
      const hit = lookupResolution(dir, "triple-1");
      assert.ok(hit);
      assert.equal(Buffer.from(hit!.resolution!, "base64").toString("utf8"), "AAA\n");
      assert.equal(hit!.mode, "100644");
      assert.equal(hit!.provenance, "take-ref:feature-a");
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  it("stores a delete resolution as a null body and the latest write wins", () => {
    const dir = tmpWorkspace();
    try {
      recordResolution(dir, "t", {
        resolution: Buffer.from("first\n").toString("base64"),
        mode: "100644",
        provenance: "take-worktree",
        recordedAt: "2026-01-01T00:00:00.000Z",
      });
      recordResolution(dir, "t", { resolution: null, mode: null, provenance: "take-ref:base", recordedAt: "2026-01-02T00:00:00.000Z" });
      const hit = lookupResolution(dir, "t");
      assert.ok(hit);
      assert.equal(hit!.resolution, null, "the latest (delete) resolution wins");
      assert.equal(hit!.mode, null);
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  it("never caches a missing/empty triple key", () => {
    const dir = tmpWorkspace();
    try {
      recordResolution(dir, undefined, { resolution: "x", mode: "100644", provenance: "take-worktree", recordedAt: "now" });
      recordResolution(dir, "", { resolution: "x", mode: "100644", provenance: "take-worktree", recordedAt: "now" });
      assert.deepEqual(readResolutionCache(dir).entries, {});
      assert.equal(lookupResolution(dir, undefined), null);
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  it("refuses a newer-versioned cache instead of misreading it", () => {
    const dir = tmpWorkspace();
    try {
      fs.writeFileSync(resolutionCachePath(dir), JSON.stringify({ version: 3, entries: {} }));
      assert.throws(() => readResolutionCache(dir), /version 3/);
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  it("namespaces newly recorded keys as file:<hash>", () => {
    const dir = tmpWorkspace();
    try {
      recordResolution(dir, "abc123", {
        resolution: Buffer.from("X\n").toString("base64"),
        mode: "100644",
        provenance: "take-ref:ours",
        recordedAt: "2026-01-01T00:00:00.000Z",
      });
      // On disk the key is namespaced so a future chunk:<sig> namespace cannot
      // collide with a whole-file key.
      const raw = /* SAFETY: asserted as { version: number; entries: JsonObject }. */ JSON.parse(fs.readFileSync(resolutionCachePath(dir), "utf8")) as { version: number; entries: JsonObject };
      assert.equal(raw.version, 2, "writing stamps version 2 so an older soda refuses the namespaced store");
      assert.ok(raw.entries["file:abc123"], "the entry is stored under the file: namespace");
      assert.equal(raw.entries["abc123"], undefined, "no bare-hash key is written");
      // Lookup by bare tripleHash still resolves it.
      assert.ok(lookupResolution(dir, "abc123"), "lookup finds the namespaced entry");
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  it("requires doctor fix before reading a legacy bare-hash entry", () => {
    const dir = tmpWorkspace();
    try {
      fs.writeFileSync(
        resolutionCachePath(dir),
        JSON.stringify({
          version: 1,
          entries: { legacyhash: { resolution: Buffer.from("L\n").toString("base64"), mode: "100644", provenance: "take-worktree", recordedAt: "x" } },
        }),
      );
      assert.throws(
        () => readResolutionCache(dir),
        <TUnparsed>(error: TUnparsed) => error instanceof SodaError && /legacy schema state version 1/i.test(error.sdMessage) && /sd doctor fix/i.test(error.hint ?? ""),
      );
      const migration = migratePersistentStore("workspace-resolution-cache", { workspaceDir: dir });
      assert.ok(migration?.changed);
      const hit = lookupResolution(dir, "legacyhash");
      assert.ok(hit, "a legacy bare-hash entry is still found");
      assert.equal(Buffer.from(hit!.resolution!, "base64").toString("utf8"), "L\n");
      const raw = /* SAFETY: asserted as { version: number; entries: JsonObject }. */ JSON.parse(fs.readFileSync(resolutionCachePath(dir), "utf8")) as { version: number; entries: JsonObject };
      assert.equal(raw.version, 2);
      assert.ok(raw.entries["file:legacyhash"]);
      assert.equal(raw.entries.legacyhash, undefined);
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });
});
