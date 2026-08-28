import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { getRepositoryRoot } from "../support/repoRoot.js";

const LIVE_ROOT = getRepositoryRoot(import.meta.url);

const GENERIC_RULES = [
  "no-chained-type-assertions",
  "no-conditional-empty-object-spread",
  "no-known-value-widening",
  "no-module-mocking",
  "no-object-parameters",
  "no-reflect-apply",
  "no-reflect-get",
  "no-runtime-typeof",
  "no-shape-in-symbol-names",
  "no-unknown-parameters",
  "no-unknown-returns",
  "no-unknown-type-aliases",
  "no-unsafe-dictionary-type",
  "no-widen-then-assert",
  "require-safety-comment-for-type-assertion",
] as const;

function runOxlint(args: string[]) {
  // npm exec + shell on Windows paid ~1.5s extra per spawn vs node oxlint/bin.
  const oxlintBin = path.join(LIVE_ROOT, "node_modules", "oxlint", "bin", "oxlint");
  return spawnSync(process.execPath, [oxlintBin, ...args], {
    cwd: LIVE_ROOT,
    encoding: "utf8",
    maxBuffer: 32 * 1024 * 1024,
  });
}

type AntiSlopBaseline = { total: number; byRule: Record<string, number> };

describe("oxlint anti-slop", () => {
  it("fails intentional fixtures with every generic anti-slop rule and inventories zero findings on lint paths", () => {
    const fixtures = runOxlint(["-c", "oxlint.config.ts", "fixtures/anti-slop"]);
    const fixtureOut = `${fixtures.stdout}\n${fixtures.stderr}`;
    assert.notEqual(fixtures.status, 0, `oxlint must fail the anti-slop fixtures:\n${fixtureOut}`);
    for (const rule of GENERIC_RULES) {
      assert.match(fixtureOut, new RegExp(`anti-slop\\(${rule}\\)`));
    }
    assert.doesNotMatch(fixtureOut, /anti-slop-effect\(/);

    // Live src/test/scripts lint restates npm run lint:oxlint (anti-slop rules are
    // error). Keep the committed zero-finding inventory as the unit assertion.
    const inventoryPath = path.join(LIVE_ROOT, "tools/oxlint/anti-slop-baseline.json");
    const inventory = /* SAFETY: asserted as AntiSlopBaseline. */ JSON.parse(fs.readFileSync(inventoryPath, "utf8")) as AntiSlopBaseline;
    assert.equal(inventory.total, 0);
    assert.deepEqual(inventory.byRule, {});
    for (const rule of GENERIC_RULES) {
      assert.equal(inventory.byRule[`anti-slop(${rule})`] ?? 0, 0);
    }
  });
});
