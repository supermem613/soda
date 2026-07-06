import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(HERE, "..", "..");
const SCRIPT_PATH = path.join(REPO_ROOT, "scripts", "interop-inventory.mjs");
const MANIFEST_PATH = path.join(REPO_ROOT, "test", "pal-manifest.json");
const MIGRATION_MAP_PATH = path.join(REPO_ROOT, "test", "interop-migration-map.json");

function writeJson(filePath: string, value: unknown) {
  fs.mkdirSync(path.dirname(filePath), { recursive: true });
  fs.writeFileSync(filePath, JSON.stringify(value, null, 2), "utf8");
}

function runInventory({ manifest, report, out }: { manifest: string; report?: string; out: string }) {
  const args = [SCRIPT_PATH, "--manifest", manifest];
  if (report) {
    args.push("--report", report);
  }
  args.push("--out", out);
  execFileSync(process.execPath, args, {
    cwd: REPO_ROOT,
    stdio: "pipe",
    encoding: "utf8",
  });
  return JSON.parse(fs.readFileSync(out, "utf8")) as Array<{
    file: string;
    runtime: string | null;
    currentRoute: string | null;
    destination: string | null;
    reason: string | null;
    notes: string | null;
  }>;
}

describe("interop inventory", () => {
  it("emits a manifest-only inventory with each manifest entry once", () => {
    const tempRoot = fs.mkdtempSync(path.join(os.tmpdir(), "interop-inventory-"));
    const manifestPath = path.join(tempRoot, "manifest.json");
    const outPath = path.join(tempRoot, "inventory.json");
    writeJson(manifestPath, {
      interop: ["test/alpha.test.ts", "test/beta.test.ts", "test/omega.test.ts"],
    });

    const inventory = runInventory({ manifest: manifestPath, out: outPath });

    assert.equal(inventory.length, 3);
    const seen = new Map<string, number>();
    for (const entry of inventory) {
      seen.set(entry.file, (seen.get(entry.file) ?? 0) + 1);
    }
    assert.deepEqual(Array.from(seen.values()).sort(), [1, 1, 1]);
    assert.deepEqual(inventory.map((entry) => entry.file), ["test/alpha.test.ts", "test/beta.test.ts", "test/omega.test.ts"]);
    for (const entry of inventory) {
      assert.equal(entry.currentRoute, "production");
      assert.equal(entry.destination, "memory");
      assert.equal(entry.reason, "manifest-listed interop entry");
      assert.equal(entry.runtime, null);
      assert.equal(entry.notes, "");
    }
  });

  it("uses report metadata to sort entries and fill runtimes", () => {
    const tempRoot = fs.mkdtempSync(path.join(os.tmpdir(), "interop-inventory-"));
    const manifestPath = path.join(tempRoot, "manifest.json");
    const reportPath = path.join(tempRoot, "report.json");
    const outPath = path.join(tempRoot, "inventory.json");
    writeJson(manifestPath, {
      interop: ["test/zeta.test.ts", "test/alpha.test.ts", "test/beta.test.ts"],
    });
    writeJson(reportPath, {
      files: [
        { file: "test/beta.test.ts", runtime: "memory", order: 0, reason: "runner reported memory", notes: "beta note" },
        { file: "test/alpha.test.ts", runtime: "production", order: 1, reason: "runner reported production", notes: "alpha note" },
        { file: "test/zeta.test.ts", runtime: "production", order: 2, reason: "runner reported production", notes: "zeta note" },
      ],
    });

    const inventory = runInventory({ manifest: manifestPath, report: reportPath, out: outPath });

    assert.deepEqual(inventory.map((entry) => entry.file), ["test/beta.test.ts", "test/alpha.test.ts", "test/zeta.test.ts"]);
    assert.equal(inventory[0]?.runtime, "memory");
    assert.equal(inventory[1]?.runtime, "production");
    assert.equal(inventory[2]?.runtime, "production");
    assert.equal(inventory[0]?.reason, "runner reported memory");
    assert.equal(inventory[1]?.notes, "alpha note");
    assert.equal(inventory[2]?.notes, "zeta note");
  });

  it("keeps the checked-in migration map aligned with the manifest", () => {
    const manifest = JSON.parse(fs.readFileSync(MANIFEST_PATH, "utf8")) as { interop?: string[] };
    assert.ok(fs.existsSync(MIGRATION_MAP_PATH), "migration map should be checked in");
    const migrationMap = JSON.parse(fs.readFileSync(MIGRATION_MAP_PATH, "utf8")) as Array<{
      file: string;
      classification?: string;
    }>;

    const interopEntries = manifest.interop ?? [];
    assert.ok(Array.isArray(migrationMap), "migration map should be an array of entries");

    const mapFiles = new Set(migrationMap.map((entry) => entry.file));
    const missingFromMap = interopEntries.filter((entry) => !mapFiles.has(entry));
    assert.deepEqual(missingFromMap, [], `manifest entries missing from migration map: ${missingFromMap.join(", ")}`);

    for (const entry of migrationMap) {
      assert.equal(entry.classification, "smoke-ring", `expected conservative smoke-ring classification for ${entry.file}`);
    }
  });
});
