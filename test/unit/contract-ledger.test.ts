import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { existsSync, readdirSync, readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

/**
 * Resolve the real repo root, not the compiled mirror.
 *
 * prepare-tests copies the whole test tree, ledger.json included, under
 * test-results/compiled, so resolving relative to import.meta.url points a
 * precompiled run at a stale snapshot of the very file this guard exists to
 * police. Climbing to the nearest package.json outside that mirror makes the
 * guard read the working tree in both source and precompiled runs.
 */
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

// The contract lane is the most expensive part of `npm run test`: 49 files carry
// roughly two thirds of all suite work because every one of them spawns real git.
// The ledger is the single registry of what is allowed to live there, and this
// guard makes it binding in BOTH directions. Adding a contract without a ledger
// entry fails, and deleting one without removing its entry fails too, so the
// lane cannot grow quietly and the cost annotations cannot rot.
//
// Enforcement split, deliberate: spawn counts are gated here and in
// test/perf-budgets.json because a process count is exact. Durations are carried
// for prioritisation only, because wall time on a loaded machine moves 2-3x and
// would make this guard flaky.

interface LedgerEntry {
  class: "boundary" | "debt" | "lean";
  spawns: number;
  gitMs: number;
  soloMs: number;
  tests: number;
  why?: string;
  plan?: string;
}

interface Ledger {
  measuredOn: string;
  laneSpawns: number;
  files: Record<string, LedgerEntry>;
}

function readLedger(): Ledger {
  return JSON.parse(readFileSync(ledgerPath, "utf8")) as Ledger;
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
      `Contract file(s) exist with no ledger entry: ${unlisted.join(", ")}. ` +
        "Every contract spawns real git and the lane is the dominant cost of `npm run test`. " +
        "Add an entry to test/contracts/ledger.json in this same change, giving class, spawns, soloMs, tests, " +
        "and either `why` (boundary: name the git behaviour only real git can show) or `plan` (debt: how it leaves the lane).",
    );
    assert.deepEqual(
      stale,
      [],
      `Ledger entr(ies) name files that no longer exist: ${stale.join(", ")}. ` +
        "Delete the entry in the same change that deleted the contract, so the ledger's costs stay trustworthy.",
    );
  });

  it("gives every entry the fields its class requires", () => {
    const ledger = readLedger();
    for (const [file, entry] of Object.entries(ledger.files)) {
      assert.ok(
        ["boundary", "debt", "lean"].includes(entry.class),
        `${file}: class must be boundary, debt or lean, got ${String(entry.class)}`,
      );
      assert.ok(Number.isInteger(entry.spawns) && entry.spawns >= 0, `${file}: spawns must be a non-negative integer`);
      assert.ok(Number.isInteger(entry.gitMs) && entry.gitMs >= 0, `${file}: gitMs must be a non-negative integer`);
      assert.ok(Number.isInteger(entry.soloMs) && entry.soloMs > 0, `${file}: soloMs must be a positive integer`);
      assert.ok(Number.isInteger(entry.tests) && entry.tests > 0, `${file}: tests must be a positive integer`);
      // Deliberately NOT asserted: gitMs <= soloMs. Git calls overlap inside a
      // file through runAsync, so summed git time legitimately exceeds that
      // file's wall clock and the comparison is not an invariant.

      if (entry.class === "boundary") {
        assert.ok(
          typeof entry.why === "string" && entry.why.length >= 40,
          `${file}: a boundary entry must explain in \`why\` which real-git behaviour justifies staying on the production PAL`,
        );
      }
      if (entry.class === "debt") {
        assert.ok(
          typeof entry.plan === "string" && entry.plan.length >= 40,
          `${file}: a debt entry must carry a \`plan\` describing how it leaves the contract lane`,
        );
      }
      if (entry.class === "lean") {
        assert.equal(entry.why, undefined, `${file}: a lean entry needs no \`why\``);
        assert.equal(entry.plan, undefined, `${file}: a lean entry needs no \`plan\``);
      }
    }
  });

  it("keeps its recorded lane spawn total consistent with its own entries", () => {
    const ledger = readLedger();
    const summed = Object.values(ledger.files).reduce((total, entry) => total + entry.spawns, 0);
    assert.equal(
      ledger.laneSpawns,
      summed,
      "ledger.laneSpawns must equal the sum of every entry's spawns; re-measure the lane and update both together",
    );
  });

  it("never records a per-file spawn count above the waiver or budget that covers it", () => {
    const ledger = readLedger();
    const budgets = JSON.parse(readFileSync(path.join(repoRoot, "test", "perf-budgets.json"), "utf8")) as {
      contracts: { perFileSpawnBudget: number; spawnWaivers: Record<string, number> };
    };
    const { perFileSpawnBudget, spawnWaivers } = budgets.contracts;

    for (const [file, entry] of Object.entries(ledger.files)) {
      const allowed = spawnWaivers[file] ?? perFileSpawnBudget;
      assert.ok(
        entry.spawns <= allowed,
        `${file}: ledger records ${entry.spawns} spawns but perf-budgets allows ${allowed}. ` +
          "The ledger and the budget disagree, so one of them is stale.",
      );
    }
  });
});
