import { strict as assert } from "node:assert";
import os from "node:os";
import path from "node:path";
import { test } from "node:test";
import { pathToFileURL } from "node:url";

import { fs } from "../../src/platform/hostFs.js";

const { measureUndoTree } = await import(pathToFileURL(path.resolve("scripts", "undo-measure.mjs")).href);

test("undo measurement stops within the file cap and reports truncation", () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "undo-measure-caps-"));
  try {
    let current = root;
    for (let index = 0; index < 20; index += 1) {
      current = path.join(current, `level-${index}`);
      fs.mkdirSync(current);
      fs.writeFileSync(path.join(current, `payload-${index}.txt`), `payload-${index}`, "utf8");
    }

    const report = measureUndoTree(root, {
      maxFiles: 3,
      maxBytes: 1024 * 1024,
      maxMs: 1_000,
      // The RSS guard measures whole-process memory and is evaluated before the
      // file cap. A realistic ceiling would let ambient runner memory decide
      // this case instead of the file cap this test exercises.
      maxRssMb: 65_536,
    });

    assert.equal(report.truncated, true);
    assert.equal(report.reason, "maxFiles");
    assert.equal(report.files, 3, "measurement counted beyond the configured file cap");
    assert.ok(report.bytes > 0);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});
