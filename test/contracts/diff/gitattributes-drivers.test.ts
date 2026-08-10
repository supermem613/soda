// AUDIT KEEP_REAL_GIT: real git attribute-driven diff drivers on path-matched filespecs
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

import { RealSdRepo, type RealSdResult } from "../../support/realSdRepo.js";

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

function mustDiffer(result: RealSdResult, label: string): string {
  assert.equal(result.status, 1, `${label} exits with git's differences status: ${result.stderr || result.stdout}`);
  return result.stdout;
}

describe("git diff --no-index honours .gitattributes diff settings", () => {
  it("applies path-matched funcname and binary rendering attributes", () => {
    const r = new RealSdRepo();
    try {
      r.writeFile(".gitattributes", "*.py diff=python\n*.lock -diff\n");
      r.writeFile("left/src/thing.py", PYTHON_SOURCE);
      r.writeFile("right/src/thing.py", PYTHON_SOURCE.replace("return OLD", "return NEW"));
      r.writeFile("left/deps.lock", "alpha\nbeta\n");
      r.writeFile("right/deps.lock", "alpha\ngamma\n");
      r.writeFile("left/py-without-attribute", PYTHON_SOURCE);
      r.writeFile("right/py-without-attribute", PYTHON_SOURCE.replace("return OLD", "return NEW"));
      r.writeFile("left/lock-without-attribute", "alpha\nbeta\n");
      r.writeFile("right/lock-without-attribute", "alpha\ngamma\n");

      const pythonMatched = mustDiffer(
        r.git(["diff", "--no-index", "--no-color", "--", "left/src/thing.py", "right/src/thing.py"]),
        "python path matched by attributes",
      );
      assert.match(
        pythonMatched,
        /^@@ [^@]*@@ def inner\(self\):/m,
        "the python driver names the enclosing def in the hunk heading",
      );

      const lockMatched = mustDiffer(
        r.git(["diff", "--no-index", "--no-color", "--", "left/deps.lock", "right/deps.lock"]),
        "lock path matched by attributes",
      );
      assert.match(
        lockMatched,
        /Binary files .* differ/,
        "a -diff path renders as binary even though its bytes are text",
      );

      const pythonUnmatched = mustDiffer(
        r.git(["diff", "--no-index", "--no-color", "--", "left/py-without-attribute", "right/py-without-attribute"]),
        "python content under unmatched names",
      );
      assert.doesNotMatch(
        pythonUnmatched,
        /^@@ [^@]*@@ def inner\(self\):/m,
        "the python funcname driver is path-selected, not content-selected",
      );

      const lockUnmatched = mustDiffer(
        r.git(["diff", "--no-index", "--no-color", "--", "left/lock-without-attribute", "right/lock-without-attribute"]),
        "lock content under unmatched names",
      );
      assert.doesNotMatch(lockUnmatched, /Binary files .* differ/, "-diff is path-selected, not content-selected");
      assert.match(lockUnmatched, /^-beta$/m, "unmatched lock content renders as text");
      assert.match(lockUnmatched, /^\+gamma$/m, "unmatched lock content renders as text");
    } finally {
      r.destroy();
    }
  });
});

// The test above proves git honours the attributes when handed the right
// filespec. This one proves soda actually hands it that filespec: it drives the
// whole render path, so it fails if the materialized scratch copies stop
// carrying the repo-relative path the patterns match. That failure is otherwise
// silent, because a dropped driver still produces a perfectly valid patch.
describe("sd diff rendered output honours .gitattributes diff settings", () => {
  it("carries the path-matched funcname and binary attributes through soda's own render", async () => {
    const r = new RealSdRepo();
    try {
      r.writeFile(".gitattributes", "*.py diff=python\n*.lock -diff\n");
      r.writeFile("src/thing.py", PYTHON_SOURCE);
      r.writeFile("deps.lock", "alpha\nbeta\n");
      r.git(["add", "-A"]);
      r.git(["commit", "-qm", "seed attribute-driven paths"]);

      r.writeFile("src/thing.py", PYTHON_SOURCE.replace("return OLD", "return NEW"));
      r.writeFile("deps.lock", "alpha\ngamma\n");

      const out = await r.runSd(["diff"]);
      assert.equal(out.status, 0, `sd diff succeeds: ${out.stderr || out.stdout}`);

      const records = (JSON.parse(out.stdout).data ?? []) as SdDiffRecord[];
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
