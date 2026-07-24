import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import path from "node:path";

import { discoveredEntryKey } from "../../src/commands/status.js";
import { normalizePath } from "../../src/workspace/pending.js";

// discoveredEntryKey replaces normalizePath(path.resolve(repoRoot, rel)) in the
// status hot loop. These cases lock the two paths byte-identical, including the
// root-repo case where a naive concat would emit a doubled separator that
// path.resolve collapses.
const isWin32 = process.platform === "win32";

function prefixFor(repoRoot: string): string {
  const fwd = repoRoot.split("\\").join("/");
  return fwd.endsWith("/") ? fwd : fwd + "/";
}

describe("discoveredEntryKey", () => {
  const rootRepo = isWin32 ? "C:\\" : "/";
  const normalRepo = isWin32 ? "C:\\Users\\dev\\repo" : "/home/dev/repo";

  const cases: Array<{ repoRoot: string; rel: string }> = [
    { repoRoot: normalRepo, rel: "a/b.txt" },
    { repoRoot: normalRepo, rel: "deep/nested/dir/file" },
    { repoRoot: normalRepo, rel: "cafe\u0301.txt" },
    { repoRoot: rootRepo, rel: "a/b.txt" },
    { repoRoot: rootRepo, rel: "file" },
  ];

  for (const { repoRoot, rel } of cases) {
    it(`matches normalizePath(resolve) for ${repoRoot} + ${rel}`, () => {
      const expected = normalizePath(path.resolve(repoRoot, rel));
      const actual = discoveredEntryKey(prefixFor(repoRoot), rel, isWin32);
      assert.equal(actual, expected);
    });
  }

  it("never emits a doubled separator for a root repo", () => {
    const key = discoveredEntryKey(prefixFor(rootRepo), "a/b.txt", isWin32);
    assert.ok(!key.includes("//"), `key should not contain '//': ${key}`);
  });
});
