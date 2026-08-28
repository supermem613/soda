import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import { getRepositoryRoot } from "../support/repoRoot.js";

const LIVE_ROOT = getRepositoryRoot(import.meta.url);

type LintTimingRecord = {
  eslintBaselineMs: number;
  eslintBaselineSource: string;
  oxlintWallMs: number;
  oxlintSampleMs: number[];
  saveMs: number;
  measuredAt: string;
};

function isFiniteInteger(value: number) {
  return Number.isInteger(value) && Number.isFinite(value);
}

function median(samples: number[]) {
  const sorted = [...samples].sort((a, b) => a - b);
  const mid = Math.floor(sorted.length / 2);
  if (sorted.length % 2 === 0) {
    return Math.round((sorted[mid - 1] + sorted[mid]) / 2);
  }
  return sorted[mid];
}

describe("oxlint lint timing", () => {
  it("records an ESLint-removed save of at least 8 seconds against the M3 baseline", () => {
    const timingPath = path.join(LIVE_ROOT, "tools", "oxlint", "lint-timing.json");
    assert.equal(fs.existsSync(timingPath), true, "expected tools/oxlint/lint-timing.json");
    const record = /* SAFETY: asserted as LintTimingRecord. */ JSON.parse(fs.readFileSync(timingPath, "utf8")) as LintTimingRecord;
    // POR m7-timing-proof: save >= ~8s. 8000 ms is 8 seconds.
    const minSaveMs = 8000;
    // M3 dual-run ESLint wall time on this sidequest, 761 files, 2026-08-27.
    assert.equal(record.eslintBaselineMs, 13066);
    assert.match(record.eslintBaselineSource, /\bM3\b/);
    assert.equal(isFiniteInteger(record.eslintBaselineMs), true);
    assert.equal(Array.isArray(record.oxlintSampleMs), true);
    assert.equal(record.oxlintSampleMs.length >= 3, true);
    for (const sample of record.oxlintSampleMs) {
      assert.equal(isFiniteInteger(sample), true);
      assert.equal(sample > 0, true);
    }
    assert.equal(record.oxlintWallMs, median(record.oxlintSampleMs));
    assert.equal(record.saveMs, record.eslintBaselineMs - record.oxlintWallMs);
    assert.equal(record.saveMs >= minSaveMs, true, `saveMs ${record.saveMs} must be >= ${minSaveMs}`);
    assert.match(record.measuredAt, /^\d{4}-\d{2}-\d{2}T/);
  });
});
