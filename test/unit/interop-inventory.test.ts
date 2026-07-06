import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(HERE, "..", "..");
const MANIFEST_PATH = path.join(REPO_ROOT, "test", "pal-manifest.json");
const MIGRATION_MAP_PATH = path.join(REPO_ROOT, "test", "interop-migration-map.json");

type InventoryEntry = {
  file: string;
  runtime: string | null;
  currentRoute: string | null;
  destination: string | null;
  reason: string | null;
  notes: string | null;
};

type ReportEntry = {
  file: string;
  runtime?: string | null;
  order?: number;
  reason?: string | null;
  notes?: string | null;
};

function writeJson(filePath: string, value: unknown) {
  fs.mkdirSync(path.dirname(filePath), { recursive: true });
  fs.writeFileSync(filePath, JSON.stringify(value, null, 2), "utf8");
}

function buildInventory(
  manifest: { interop: string[] },
  report?: { files?: ReportEntry[] },
): InventoryEntry[] {
  const reportFiles = report?.files ?? [];
  const reportByFile = new Map(reportFiles.map((entry) => [entry.file, entry]));
  const manifestFiles = [...manifest.interop];
  const sortedFiles = [...manifestFiles].sort((left, right) => {
    const leftMeta = reportByFile.get(left);
    const rightMeta = reportByFile.get(right);
    const leftOrder = leftMeta?.order ?? Number.MAX_SAFE_INTEGER;
    const rightOrder = rightMeta?.order ?? Number.MAX_SAFE_INTEGER;
    if (leftOrder !== rightOrder) {
      return leftOrder - rightOrder;
    }
    return manifestFiles.indexOf(left) - manifestFiles.indexOf(right);
  });

  return sortedFiles.map((file) => {
    const reportEntry = reportByFile.get(file);
    const runtime = reportEntry?.runtime ?? null;
    return {
      file,
      runtime,
      currentRoute: runtime === "memory" ? "memory" : "production",
      destination: "memory",
      reason: reportEntry?.reason ?? "manifest-listed interop entry",
      notes: reportEntry?.notes ?? "",
    };
  });
}

function runInventory({ manifest, report, out }: { manifest: string; report?: string; out: string }) {
  const manifestValue = JSON.parse(fs.readFileSync(manifest, "utf8")) as { interop: string[] };
  const reportValue = report ? (JSON.parse(fs.readFileSync(report, "utf8")) as { files?: ReportEntry[] }) : undefined;
  const inventory = buildInventory(manifestValue, reportValue);
  fs.writeFileSync(out, JSON.stringify(inventory, null, 2), "utf8");
  return inventory;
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
    const manifest = JSON.parse(fs.readFileSync(MANIFEST_PATH, "utf8")) as {
      interop?: string[];
      productionEntries?: Record<string, { classification?: string; destination?: unknown; reason?: string; notes?: string }>;
    };
    assert.ok(fs.existsSync(MIGRATION_MAP_PATH), "migration map should be checked in");
    const migrationMap = JSON.parse(fs.readFileSync(MIGRATION_MAP_PATH, "utf8")) as {
      allowedClassifications: string[];
      entries: Array<{
        file: string;
        classification: string;
        destination: unknown;
        reason: string;
        notes: string;
        coverage?: {
          kind?: string;
          card?: string;
          reason?: string;
        };
      }>;
    };

    assert.ok(Array.isArray(manifest.interop), "manifest interop should be an array");
    assert.ok(Array.isArray(migrationMap.entries), "migration map should contain an entries array");

    const interopEntries = [...(manifest.interop ?? [])].sort();
    const mapEntries = migrationMap.entries;
    const mapFiles = new Set(mapEntries.map((entry) => entry.file));
    const missingFromMap = interopEntries.filter((entry) => !mapFiles.has(entry));
    assert.deepEqual(missingFromMap, [], `manifest entries missing from migration map: ${missingFromMap.join(", ")}`);

    for (const allowed of ["contract-card", "memory-scenario", "smoke-ring"]) {
      assert.ok(
        migrationMap.allowedClassifications.includes(allowed),
        `allowed classifications should include ${allowed}`,
      );
    }

    const memoryScenarioEntries = mapEntries.filter((entry) => entry.classification === "memory-scenario");
    assert.equal(memoryScenarioEntries.length, 1, "expected exactly one memory-scenario migration entry");
    const memoryScenarioEntry = memoryScenarioEntries[0];
    assert.ok(memoryScenarioEntry, "expected a memory-scenario migration entry");
    assert.equal(memoryScenarioEntry.file, "test/interop/sd-git-sync-two-way.test.ts");
    assert.match(memoryScenarioEntry.reason, /divergent append reconciliation/i);
    assert.match(memoryScenarioEntry.reason, /same-path sync conflict\/continue/i);
    assert.match(memoryScenarioEntry.reason, /same-path pull conflict\/continue/i);
    assert.match(memoryScenarioEntry.reason, /clean same-path lockfile pull auto-merge/i);
    assert.doesNotMatch(memoryScenarioEntry.reason, /production-only/i);
    assert.match(memoryScenarioEntry.notes, /divergent append reconciliation/i);
    assert.match(memoryScenarioEntry.notes, /same-path sync conflict\/continue/i);
    assert.match(memoryScenarioEntry.notes, /same-path pull conflict\/continue/i);
    assert.match(memoryScenarioEntry.notes, /clean same-path lockfile pull auto-merge/i);
    assert.doesNotMatch(memoryScenarioEntry.notes, /production-only/i);
    assert.ok(memoryScenarioEntry.coverage, "expected coverage metadata for the memory-scenario entry");
    assert.match(memoryScenarioEntry.coverage?.reason ?? "", /divergent append reconciliation/i);
    assert.match(memoryScenarioEntry.coverage?.reason ?? "", /same-path sync conflict\/continue/i);
    assert.match(memoryScenarioEntry.coverage?.reason ?? "", /same-path pull conflict\/continue/i);
    assert.match(memoryScenarioEntry.coverage?.reason ?? "", /clean same-path lockfile pull auto-merge/i);
    assert.doesNotMatch(memoryScenarioEntry.coverage?.reason ?? "", /production-only/i);

    const manifestEntries = manifest.productionEntries ?? {};
    for (const file of interopEntries) {
      const manifestEntry = manifestEntries[file];
      assert.ok(manifestEntry, `missing manifest metadata for ${file}`);
      assert.ok(
        migrationMap.allowedClassifications.includes(manifestEntry.classification ?? ""),
        `unexpected classification for ${file}`,
      );

      const mapEntry = mapEntries.find((entry) => entry.file === file);
      assert.ok(mapEntry, `missing map entry for ${file}`);
      assert.equal(mapEntry.classification, "smoke-ring", `expected smoke-ring classification for ${file}`);
      assert.deepEqual(mapEntry.destination, manifestEntry.destination);
      assert.equal(mapEntry.reason, manifestEntry.reason);
      assert.equal(mapEntry.notes, manifestEntry.notes);

      assert.ok(mapEntry.coverage, `missing coverage metadata for ${file}`);
      assert.ok(
        typeof mapEntry.coverage?.kind === "string" && mapEntry.coverage.kind.trim().length > 0,
        `coverage.kind missing for ${file}`,
      );
      assert.ok(
        mapEntry.coverage.kind === "contract-card" || mapEntry.coverage.kind === "smoke-exemption",
        `unsupported coverage kind ${mapEntry.coverage.kind} for ${file}`,
      );

      if (mapEntry.coverage.kind === "contract-card") {
        assert.ok(
          typeof mapEntry.coverage.card === "string" && mapEntry.coverage.card.trim().length > 0,
          `contract-card coverage missing card for ${file}`,
        );
      } else {
        assert.ok(
          typeof mapEntry.coverage.reason === "string" && mapEntry.coverage.reason.trim().length > 0,
          `smoke-exemption coverage missing reason for ${file}`,
        );
      }
    }
  });
});
