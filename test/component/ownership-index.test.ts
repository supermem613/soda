import { strict as assert } from "node:assert";
import { describe, it } from "node:test";

import {
  OwnershipIndexError,
  captureOwnershipIndex,
  refreshOwnershipIndex,
  type OwnershipIndexEntry,
} from "../../src/git/ownershipIndex.js";
import { TestRepo } from "./harness.js";

function memoryIndex(repo: TestRepo): Map<string, OwnershipIndexEntry[]> {
  const result = repo.runGit(["ls-files", "--stage", "-z"]);
  assert.equal(result.status, 0, result.stderr);
  const entries = new Map<string, OwnershipIndexEntry[]>();
  for (const record of result.stdout.split("\0").filter(Boolean)) {
    const tab = record.indexOf("\t");
    assert.notEqual(tab, -1, `malformed ls-files record: ${JSON.stringify(record)}`);
    const [mode, oid, stageText] = record.slice(0, tab).split(" ");
    const entry = {
      mode: mode!,
      oid: oid!,
      stage: Number(stageText),
    };
    const repoPath = record.slice(tab + 1);
    const paths = entries.get(repoPath) ?? [];
    paths.push(entry);
    entries.set(repoPath, paths);
  }
  return entries;
}

function memoryHash(repo: TestRepo, body: string): string {
  const result = repo.runGit(["hash-object", "-w", "--stdin"], { input: body });
  assert.equal(result.status, 0, result.stderr);
  return result.stdout.trim();
}

function assertRecoveryRequired(action: () => void, repoPath: string): void {
  let recoveryError: OwnershipIndexError | undefined;
  try {
    action();
  } catch (error) {
    if (error instanceof OwnershipIndexError) {
      recoveryError = error;
    } else {
      throw error;
    }
  }
  assert.ok(recoveryError, "expected OWNERSHIP_RECOVERY_REQUIRED");
  assert.match(recoveryError.message, /OWNERSHIP_RECOVERY_REQUIRED/);
  assert.ok(recoveryError.message.includes(repoPath), `error must identify ${JSON.stringify(repoPath)}`);
}

describe("selected Git index ownership", () => {
  it("captures exact selected entries, empty selections, and newline paths", () => {
    const newlinePath = "line\nbreak.txt";
    const repo = new TestRepo({
      seed: [
        ["selected.txt", "selected base\n", "seed selected"],
        ["unrelated.txt", "unrelated base\n", "seed unrelated"],
        [newlinePath, "newline base\n", "seed newline"],
      ],
    });
    try {
      const expected = memoryIndex(repo);
      const captured = captureOwnershipIndex(repo.cwd, ["selected.txt", "missing.txt", newlinePath]);
      assert.deepEqual(Object.keys(captured), ["selected.txt", "missing.txt", newlinePath]);
      assert.deepEqual(captured["selected.txt"], expected.get("selected.txt"));
      assert.deepEqual(captured["missing.txt"], []);
      assert.deepEqual(captured[newlinePath], expected.get(newlinePath));
    } finally {
      repo.destroy();
    }
  });

  it("refreshes before to after, skips already-after, and preserves unrelated staged entries", () => {
    const newlinePath = "selected\nname.txt";
    const repo = new TestRepo({
      seed: [
        [newlinePath, "before\n", "seed selected"],
        ["unrelated.txt", "base\n", "seed unrelated"],
      ],
    });
    try {
      const before = captureOwnershipIndex(repo.cwd, [newlinePath])[newlinePath]!;
      const after: OwnershipIndexEntry[] = [{ ...before[0]!, oid: memoryHash(repo, "after\n") }];

      repo.writeFile("unrelated.txt", "independently staged\n");
      assert.equal(repo.runGit(["add", "--", "unrelated.txt"]).status, 0);
      const unrelatedBefore = captureOwnershipIndex(repo.cwd, ["unrelated.txt"])["unrelated.txt"];

      refreshOwnershipIndex(repo.cwd, [{ path: newlinePath, index: { before, after } }]);
      assert.deepEqual(captureOwnershipIndex(repo.cwd, [newlinePath])[newlinePath], after);
      assert.deepEqual(captureOwnershipIndex(repo.cwd, ["unrelated.txt"])["unrelated.txt"], unrelatedBefore);

      const fullIndexBeforeNoop = repo.runGit(["ls-files", "--stage", "-z"]).stdout;
      refreshOwnershipIndex(repo.cwd, [{ path: newlinePath, index: { before, after } }]);
      assert.equal(repo.runGit(["ls-files", "--stage", "-z"]).stdout, fullIndexBeforeNoop);
    } finally {
      repo.destroy();
    }
  });

  it("refuses an unexpected selected entry without changing selected or unrelated staged content", () => {
    const repo = new TestRepo({
      seed: [
        ["selected.txt", "before\n", "seed selected"],
        ["unrelated.txt", "unrelated base\n", "seed unrelated"],
      ],
    });
    try {
      const before = captureOwnershipIndex(repo.cwd, ["selected.txt"])["selected.txt"]!;
      const after: OwnershipIndexEntry[] = [{ ...before[0]!, oid: memoryHash(repo, "owned after\n") }];
      repo.writeFile("selected.txt", "concurrently staged\n");
      assert.equal(repo.runGit(["add", "--", "selected.txt"]).status, 0);
      repo.writeFile("unrelated.txt", "independently staged\n");
      assert.equal(repo.runGit(["add", "--", "unrelated.txt"]).status, 0);
      const unexpected = repo.runGit(["ls-files", "--stage", "-z"]).stdout;

      assertRecoveryRequired(
        () => refreshOwnershipIndex(repo.cwd, [{ path: "selected.txt", index: { before, after } }]),
        "selected.txt",
      );
      assert.equal(repo.runGit(["ls-files", "--stage", "-z"]).stdout, unexpected);
    } finally {
      repo.destroy();
    }
  });

});
