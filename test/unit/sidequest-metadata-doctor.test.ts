import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { auditSidequestMetadata, repairSidequestMetadata } from "../../src/doctor/metadataHygiene.js";
import type { SidequestEntry } from "../../src/domain/types.js";
import type { JsonObject } from "../../src/domain/json.js";
import { isObjectOrNull } from "../../src/domain/runtime-type.js";
import { mutateGlobalSidequests, readGlobalSidequests } from "../../src/workspace/globalSidequests.js";
import { profileSidequestsRegistryPath } from "../../src/config/paths.js";

function makeEntry(name: string, extras: Partial<SidequestEntry> = {}): SidequestEntry {
  return {
    name,
    path: path.join(os.tmpdir(), name),
    wtName: `${name}-wt`,
    originWtName: "main",
    repoRoot: path.join(os.tmpdir(), "repo"),
    stream: name,
    originStream: "default",
    originRef: "refs/heads/main",
    baseSha: "0000000000000000000000000000000000000000",
    state: "active",
    createdAt: new Date().toISOString(),
    ...extras,
  };
}

function isObjectRecord<TUnparsed>(value: TUnparsed): value is TUnparsed & JsonObject {
  return isObjectOrNull(value) && value !== null && !Array.isArray(value);
}

function writeInvalidMetadataPair(homeDir: string, name: string, key: string, value: number): void {
  const registryPath = profileSidequestsRegistryPath(homeDir);
  const parsed: unknown = JSON.parse(fs.readFileSync(registryPath, "utf8"));
  assert.ok(isObjectRecord(parsed));
  const sidequests = parsed.sidequests;
  assert.ok(isObjectRecord(sidequests));
  const entry = sidequests[name];
  assert.ok(isObjectRecord(entry));
  entry.metadata = { [key]: value };
  fs.writeFileSync(registryPath, JSON.stringify(parsed));
}

describe("sidequest metadata doctor hygiene", () => {
  it("audits invalid pairs, oversized bags, and orphan bags without mutating on audit", async () => {
    const homeDir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-meta-doc-")));
    try {
      await mutateGlobalSidequests(homeDir, (registry) => {
        registry.sidequests["bad-pair"] = makeEntry("bad-pair");
        registry.sidequests["empty-bag"] = makeEntry("empty-bag", {
          metadata: {},
        });
        registry.sidequests["orphan-husk"] = makeEntry("orphan-husk", {
          state: "orphaned",
          metadata: { run: "left" },
        });
        registry.sidequests["clean"] = makeEntry("clean", {
          metadata: { ok: "1" },
        });
      });
      writeInvalidMetadataPair(homeDir, "bad-pair", "k", 1);
      const beforeBytes = fs.readFileSync(profileSidequestsRegistryPath(homeDir));
      const findings = auditSidequestMetadata(homeDir);
      const afterBytes = fs.readFileSync(profileSidequestsRegistryPath(homeDir));
      assert.deepEqual(beforeBytes, afterBytes, "audit must be byte-identical read-only");
      const classes = findings.map((f) => `${f.entryName}:${f.className}`).sort();
      assert.ok(classes.includes("bad-pair:invalid-pair"));
      assert.ok(classes.includes("empty-bag:orphan-bag"));
      assert.ok(classes.includes("orphan-husk:orphan-bag"));
      assert.equal(classes.some((c) => c.startsWith("clean:")), false);
    } finally {
      fs.rmSync(homeDir, { recursive: true, force: true });
    }
  });

  it("repair drops invalid pairs and clears orphan bags without deleting entries", async () => {
    const homeDir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-meta-fix-")));
    try {
      await mutateGlobalSidequests(homeDir, (registry) => {
        registry.sidequests["bad-pair"] = makeEntry("bad-pair");
        registry.sidequests["orphan-husk"] = makeEntry("orphan-husk", {
          state: "orphaned",
          metadata: { run: "left" },
        });
      });
      writeInvalidMetadataPair(homeDir, "bad-pair", "k", 1);
      const repair = await repairSidequestMetadata(homeDir);
      assert.ok(repair.repaired.includes("bad-pair"));
      assert.ok(repair.repaired.includes("orphan-husk"));
      const registry = readGlobalSidequests(homeDir);
      assert.ok(registry.sidequests["bad-pair"], "entry must remain");
      assert.equal(registry.sidequests["bad-pair"]?.metadata, undefined);
      assert.ok(registry.sidequests["orphan-husk"], "orphaned entry must remain");
      assert.equal(registry.sidequests["orphan-husk"]?.metadata, undefined);
      assert.equal(auditSidequestMetadata(homeDir).length, 0);
    } finally {
      fs.rmSync(homeDir, { recursive: true, force: true });
    }
  });
});
