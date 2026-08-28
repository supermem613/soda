import { readFileSync } from "node:fs";
import { test } from "node:test";
import assert from "node:assert/strict";
import { renderReviewFrame } from "../../src/tdiff/frame.js";
import { normalizeVdiffRecords } from "../../src/review/normalize.js";
import type { VdiffRecord } from "../../src/review/records.js";

const capture = /* SAFETY: asserted as { data: VdiffRecord[] }. */ JSON.parse(
  readFileSync("test/fixtures/shared-core/diff-one.capture.json", "utf8"),
) as { data: VdiffRecord[] };

test("tdiff frame renders a sanitized deterministic review from normalized records", () => {
  const records = structuredClone(capture.data);
  records.push({ kind: "file", path: "unsafe\u001b[31m\n\u202ename.txt", action: "edit", cl: "default" });

  const frame = renderReviewFrame(normalizeVdiffRecords(records), { width: 100, height: 20 });

  assert.equal(frame.width, 100);
  assert.equal(frame.height, 20);
  assert.equal(frame.lines.length, 20);
  assert.match(frame.lines.join("\n"), /a\.txt/);
  assert.match(frame.lines.join("\n"), /-two/);
  assert.match(frame.lines.join("\n"), /\+TWO/);
  assert.match(frame.lines.join("\n"), /unsafe\[31mname\.txt/);
  assert.equal(frame.lines.join("\n").includes("\u001b"), false);
});
