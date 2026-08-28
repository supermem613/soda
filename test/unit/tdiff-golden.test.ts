import { readFileSync } from "node:fs";
import { test } from "node:test";
import assert from "node:assert/strict";
import { normalizeVdiffRecords } from "../../src/review/normalize.js";
import type { VdiffRecord } from "../../src/review/records.js";
import { renderReviewFrame } from "../../src/tdiff/frame.js";

test("tdiff owns a frozen terminal golden for the shared capture", () => {
  const capture = /* SAFETY: asserted as { data: VdiffRecord[] }. */ JSON.parse(
    readFileSync("test/fixtures/shared-core/diff-one.capture.json", "utf8"),
  ) as { data: VdiffRecord[] };
  const frame = renderReviewFrame(normalizeVdiffRecords(capture.data), { width: 60, height: 20 });
  const golden = readFileSync("test/fixtures/tdiff/diff-one.golden.txt", "utf8");
  assert.equal(frame.lines.join("\n") + "\n", golden);
});
