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
  return spawnSync("npm", ["exec", "--", "oxlint", ...args], {
    cwd: LIVE_ROOT,
    encoding: "utf8",
    shell: process.platform === "win32",
    maxBuffer: 32 * 1024 * 1024,
  });
}

type AntiSlopLintJson = { diagnostics?: Array<{ code?: string }> };
type AntiSlopBaseline = { total: number; byRule: Record<string, number> };

function antiSlopCounts(stdout: string) {
  const parsed = /* SAFETY: asserted as AntiSlopLintJson. */ JSON.parse(stdout) as AntiSlopLintJson;
  const counts: Record<string, number> = {};
  for (const item of parsed.diagnostics ?? []) {
    const code = item.code ?? "";
    if (!code.startsWith("anti-slop(")) {
      continue;
    }
    counts[code] = (counts[code] ?? 0) + 1;
  }
  return counts;
}

describe("oxlint anti-slop", () => {
  it("lists every generic anti-slop rule and inventories warn findings on lint paths", () => {
    const fixtures = runOxlint(["-c", "oxlint.config.ts", "fixtures/anti-slop"]);
    assert.equal(fixtures.status, 0, `fixture warn run failed:\n${fixtures.stdout}\n${fixtures.stderr}`);
    const fixtureOut = `${fixtures.stdout}\n${fixtures.stderr}`;
    for (const rule of GENERIC_RULES) {
      assert.match(fixtureOut, new RegExp(`anti-slop\\(${rule}\\)`));
    }
    assert.doesNotMatch(fixtureOut, /anti-slop-effect\(/);

    const lint = runOxlint(["-c", "oxlint.config.ts", "-f", "json", "src/", "test/", "scripts/"]);
    assert.equal(lint.status, 0, `anti-slop warn must not fail lint:oxlint:\n${lint.stderr}`);
    const counts = antiSlopCounts(lint.stdout);
    const inventoryPath = path.join(LIVE_ROOT, "tools/oxlint/anti-slop-baseline.json");
    const inventory = /* SAFETY: asserted as AntiSlopBaseline. */ JSON.parse(fs.readFileSync(inventoryPath, "utf8")) as AntiSlopBaseline;
    const total = Object.values(counts).reduce((sum, n) => sum + n, 0);
    assert.equal(inventory.total, total);
    assert.deepEqual(inventory.byRule, counts);
  });

  it("has zero findings for cleared anti-slop rules on lint paths", () => {
    const lint = runOxlint(["-c", "oxlint.config.ts", "-f", "json", "src/", "test/", "scripts/"]);
    assert.equal(lint.status, 0, `lint:oxlint must stay green:\n${lint.stderr}`);
    const counts = antiSlopCounts(lint.stdout);
    assert.equal(counts["anti-slop(no-object-parameters)"] ?? 0, 0);
    assert.equal(counts["anti-slop(no-reflect-get)"] ?? 0, 0);
    assert.equal(counts["anti-slop(no-unknown-returns)"] ?? 0, 0);
    assert.equal(counts["anti-slop(no-chained-type-assertions)"] ?? 0, 0);
    assert.equal(counts["anti-slop(no-conditional-empty-object-spread)"] ?? 0, 0);
    assert.equal(counts["anti-slop(no-shape-in-symbol-names)"] ?? 0, 0);
    assert.equal(counts["anti-slop(no-known-value-widening)"] ?? 0, 0);
    assert.equal(counts["anti-slop(no-unknown-parameters)"] ?? 0, 0);
    assert.equal(counts["anti-slop(no-unsafe-dictionary-type)"] ?? 0, 0);
    assert.equal(counts["anti-slop(no-runtime-typeof)"] ?? 0, 0);
    assert.equal(counts["anti-slop(require-safety-comment-for-type-assertion)"] ?? 0, 0);
  });
});
