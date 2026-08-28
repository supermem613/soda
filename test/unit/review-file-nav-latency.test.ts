import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import {
  measureReviewFileNavAtSize,
  runReviewFileNavBench,
  type BenchReport,
} from "../../scripts/bench-review-file-nav.js";

const here = path.dirname(fileURLToPath(import.meta.url));
const fixtures = path.resolve(here, "../fixtures/review");
const baselinePath = path.join(fixtures, "file-nav-latency-baseline.json");
const budgetsPath = path.join(fixtures, "file-nav-latency-budgets.json");

interface Budgets {
  requiredSizes: number[];
  ceilingsMs: Record<
    string,
    {
      buildIndexMs: number;
      filterEmptyMs: number;
      filterHitMs: number;
      filterMissMs: number;
      stepWrapMs: number;
    }
  >;
}

function loadJson<T>(filePath: string): T {
  return /* SAFETY: asserted as T. */ JSON.parse(readFileSync(filePath, "utf8")) as T;
}

test("committed baseline covers required large-review sizes", () => {
  const baseline = loadJson<BenchReport>(baselinePath);
  const budgets = loadJson<Budgets>(budgetsPath);
  const sizes = new Set(baseline.sizes.map((row) => row.files));
  for (const required of budgets.requiredSizes) {
    assert.ok(sizes.has(required), `baseline missing size ${required}`);
  }
  for (const row of baseline.sizes) {
    assert.ok(row.buildIndexMs > 0, `buildIndexMs must be positive at ${row.files}`);
    assert.ok(row.filterHitMs >= 0, `filterHitMs missing at ${row.files}`);
  }
});

test("live 2000-file file-nav microbench stays under measured CI ceilings", () => {
  const budgets = loadJson<Budgets>(budgetsPath);
  const ceiling = budgets.ceilingsMs["2000"];
  assert.ok(ceiling, "budgets must define 2000-file ceilings");

  // Fewer iterations than the committed baseline script; still enough to catch O(n^2).
  const measured = measureReviewFileNavAtSize(2000, 8, 2);
  assert.ok(measured.buildIndexMs <= ceiling.buildIndexMs, `buildIndexMs ${measured.buildIndexMs} > ${ceiling.buildIndexMs}`);
  assert.ok(measured.filterEmptyMs <= ceiling.filterEmptyMs, `filterEmptyMs ${measured.filterEmptyMs} > ${ceiling.filterEmptyMs}`);
  assert.ok(measured.filterHitMs <= ceiling.filterHitMs, `filterHitMs ${measured.filterHitMs} > ${ceiling.filterHitMs}`);
  assert.ok(measured.filterMissMs <= ceiling.filterMissMs, `filterMissMs ${measured.filterMissMs} > ${ceiling.filterMissMs}`);
  assert.ok(measured.stepWrapMs <= ceiling.stepWrapMs, `stepWrapMs ${measured.stepWrapMs} > ${ceiling.stepWrapMs}`);
});

test("runReviewFileNavBench returns sorted size rows", () => {
  const report = runReviewFileNavBench([50, 25]);
  assert.deepEqual(
    report.sizes.map((row) => row.files),
    [25, 50],
  );
});
