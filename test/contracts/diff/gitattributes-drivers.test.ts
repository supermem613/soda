// `sd diff` must honour the repository's .gitattributes diff settings.
//
// The rendered patch is produced by `git diff --no-index` over materialized
// copies of each side. git resolves diff attributes from the filespec it is
// given, so those copies have to carry the path the attribute patterns expect.
// Materializing them under names that do not match, for example a bare index,
// silently drops the driver: the hunk heading falls back to git's default rule
// and a `-diff` path renders as text instead of binary.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";

import { RealSdRepo } from "../../support/realSdRepo.js";

interface SdDiffRecord {
  path: string;
  diff: string;
}

const PYTHON_SOURCE = [
  "class Thing:",
  "    def outer(self):",
  "        return 1",
  "",
  "    def inner(self):",
  "        a = 1",
  "        b = 2",
  "        c = 3",
  "        d = 4",
  "        e = 5",
  "        f = 6",
  "        return OLD",
  "",
].join("\n");


describe("gitattributes diff drivers through sd diff", () => {
  // PRODUCT-only: sd diff materializes attribute-matched paths and must keep
  // drivers. Raw git no-index matched/unmatched arms were git attribute
  // education, not soda materialization.
  it("preserves path-matched drivers through sd diff materialization", async () => {
    // Zero-git tip already has .gitattributes + committed OLD src/thing.py + deps.lock.
    const r = new RealSdRepo({ seed: "gitattributes-drivers" });
    try {
      r.writeFile("src/thing.py", PYTHON_SOURCE.replace("return OLD", "return NEW"));
      r.writeFile("deps.lock", "alpha\ngamma\n");

      const out = await r.runSd(["diff"]);
      assert.equal(out.status, 0, `sd diff succeeds: ${out.stderr || out.stdout}`);

      const records = /* SAFETY: asserted as SdDiffRecord[]. */ (JSON.parse(out.stdout).data ?? []) as SdDiffRecord[];
      const python = records.find((record) => String(record.path).endsWith("thing.py"));
      const lock = records.find((record) => String(record.path).endsWith("deps.lock"));

      assert.ok(python, "sd diff reports the attribute-matched python file");
      assert.match(
        python.diff,
        /^@@ [^@]*@@ def inner\(self\):/m,
        "sd diff's rendered hunk heading names the enclosing def, so the python driver survived materialization",
      );

      assert.ok(lock, "sd diff reports the attribute-matched lock file");
      assert.match(
        lock.diff,
        /Binary files .* differ/,
        "sd diff renders a -diff path as binary, so the attribute survived materialization",
      );
    } finally {
      r.destroy();
    }
  });
});
