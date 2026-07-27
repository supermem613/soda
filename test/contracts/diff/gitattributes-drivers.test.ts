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

interface DiffRecord {
  kind?: string;
  path?: string;
  diff?: string;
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

async function diffRecords(r: RealSdRepo): Promise<DiffRecord[]> {
  const out = await r.runSd(["diff"]);
  assert.equal(out.status, 0, out.stderr || out.stdout);
  return (JSON.parse(out.stdout) as { data: DiffRecord[] }).data;
}

function recordFor(records: DiffRecord[], name: string): DiffRecord {
  const found = records.find((d) => d.kind === "file" && d.path === name);
  assert.ok(found, `diff record for ${name} is present`);
  return found!;
}

describe("sd diff honours .gitattributes diff settings", () => {
  // Both attributes are exercised in one fixture repo: each RealSdRepo costs a
  // real git init and commit, and this file would otherwise be among the
  // slowest in the suite.
  it("applies the funcname driver and -diff from .gitattributes", async () => {
    const r = new RealSdRepo();
    try {
      r.writeFile(".gitattributes", "*.py diff=python\n*.lock -diff\n");
      r.writeFile("src/thing.py", PYTHON_SOURCE);
      r.writeFile("deps.lock", "alpha\nbeta\n");
      r.git(["add", "."]);
      r.git(["commit", "-qm", "seed"]);
      assert.equal((await r.runSd(["init"])).status, 0);

      r.writeFile("src/thing.py", PYTHON_SOURCE.replace("return OLD", "return NEW"));
      r.writeFile("deps.lock", "alpha\ngamma\n");
      assert.equal((await r.runSd(["assign", "-c", "default", "src/thing.py", "deps.lock"])).status, 0);

      const records = await diffRecords(r);
      assert.match(
        recordFor(records, "src/thing.py").diff ?? "",
        /^@@ [^@]*@@ def inner\(self\):/m,
        "the python driver names the enclosing def in the hunk heading",
      );
      assert.match(
        recordFor(records, "deps.lock").diff ?? "",
        /Binary files .* differ/,
        "a -diff path renders as binary even though its bytes are text",
      );
    } finally {
      r.destroy();
    }
  });
});
