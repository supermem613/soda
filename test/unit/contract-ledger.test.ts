import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { existsSync, readdirSync, readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import type { JsonObject } from "../../src/domain/json.js";

function findRepoRoot(start: string): string {
  let dir = start;
  for (;;) {
    const inCompiledMirror = dir.split(path.sep).includes("test-results");
    if (!inCompiledMirror && existsSync(path.join(dir, "package.json"))) {
      return dir;
    }
    const parent = path.dirname(dir);
    if (parent === dir) {
      throw new Error(`could not locate the repo root above ${start}`);
    }
    dir = parent;
  }
}

const repoRoot = findRepoRoot(fileURLToPath(new URL(".", import.meta.url)));
const contractsDir = path.join(repoRoot, "test", "contracts");
const ledgerPath = path.join(contractsDir, "ledger.json");

interface LedgerEntry {
  spawns: number;
}

interface Ledger {
  laneSpawns: number;
  files: Record<string, LedgerEntry>;
}

function readLedger(): Ledger {
  return /* SAFETY: asserted as Ledger. */ JSON.parse(readFileSync(ledgerPath, "utf8")) as Ledger;
}

function walkContractFiles(dir: string): string[] {
  const out: string[] = [];
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      out.push(...walkContractFiles(full));
    } else if (entry.isFile() && entry.name.endsWith(".test.ts")) {
      out.push(path.relative(repoRoot, full).split(path.sep).join("/"));
    }
  }
  return out;
}

describe("contract ledger", () => {
  it("lists exactly the contract files that exist on disk", () => {
    const ledger = readLedger();
    const onDisk = walkContractFiles(contractsDir).sort();
    const listed = Object.keys(ledger.files).sort();

    const unlisted = onDisk.filter((f) => !listed.includes(f));
    const stale = listed.filter((f) => !onDisk.includes(f));

    assert.deepEqual(
      unlisted,
      [],
      `Contract file(s) with no ledger entry: ${unlisted.join(", ")}. Add spawns for each.`,
    );
    assert.deepEqual(
      stale,
      [],
      `Ledger entr(ies) for missing files: ${stale.join(", ")}. Remove them.`,
    );
  });

  it("requires a non-negative integer spawn count per file", () => {
    const ledger = readLedger();
    for (const [file, entry] of Object.entries(ledger.files)) {
      assert.ok(
        Number.isInteger(entry.spawns) && entry.spawns >= 0,
        `${file}: spawns must be a non-negative integer`,
      );
    }
  });

  it("keeps laneSpawns equal to the sum of per-file spawns", () => {
    const ledger = readLedger();
    const summed = Object.values(ledger.files).reduce((total, entry) => total + entry.spawns, 0);
    assert.equal(
      ledger.laneSpawns,
      summed,
      "ledger.laneSpawns must equal the sum of every entry's spawns",
    );
  });

  it("is the only spawn authority in perf-budgets (no dual ceiling fields)", () => {
    const budgets = /* SAFETY: asserted as { contracts?: JsonObject; }. */ JSON.parse(readFileSync(path.join(repoRoot, "test", "perf-budgets.json"), "utf8")) as {
      contracts?: JsonObject;
    };
    const contracts = budgets.contracts ?? {};
    for (const banned of [
      "laneSpawnBaseline",
      "ceilingRaises",
      "perFileSpawnBudget",
      "spawnWaivers",
      "laneFileCount",
      "laneDescendantSpawns",
    ]) {
      assert.equal(
        Object.prototype.hasOwnProperty.call(contracts, banned),
        false,
        `perf-budgets.contracts must not carry ${banned}; ledger.json owns spawn counts`,
      );
    }
  });
});
