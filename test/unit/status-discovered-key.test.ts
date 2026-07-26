import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import path from "node:path";

import { discoveredEntryKey } from "../../src/commands/status.js";
import { normalizePath } from "../../src/workspace/pending.js";

// discoveredEntryKey is the dedup key for a discovered git-status entry. It is
// repo-relative, and these cases lock it byte-identical to normalizePath over
// the same relative path, which is how pending records are folded into the same
// key space. Keys must stay relative: an absolute key costs a second long string
// per entry, which dominates peak memory on a very large worktree.
const isWin32 = process.platform === "win32";

describe("discoveredEntryKey", () => {
  const cases: string[] = [
    "a/b.txt",
    "deep/nested/dir/file",
    "cafe\u0301.txt",
    "file",
    "Mixed/Case/Path.TXT",
  ];

  for (const rel of cases) {
    it(`matches normalizePath for ${rel}`, () => {
      assert.equal(discoveredEntryKey(rel, isWin32), normalizePath(rel));
    });
  }

  it("stays relative so it never carries the repo root", () => {
    const key = discoveredEntryKey("a/b.txt", isWin32);
    assert.equal(key, "a/b.txt");
  });

  it("folds a pending record's absolute path onto the same key", () => {
    const repoRoot = isWin32 ? "C:\\Users\\dev\\repo" : "/home/dev/repo";
    const absolute = path.join(repoRoot, "deep", "nested", "file.txt");
    const pendingKey = normalizePath(path.relative(repoRoot, absolute));
    assert.equal(pendingKey, discoveredEntryKey("deep/nested/file.txt", isWin32));
  });
});
