import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import { describe, it } from "node:test";

import {
  OwnershipIndexError,
  captureOwnershipIndex,
  refreshOwnershipIndex,
  type OwnershipIndexEntry,
} from "../../../src/git/ownershipIndex.js";
import { RealSdRepo } from "../../support/realSdRepo.js";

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

function stageIndexInfo(repo: RealSdRepo, input: string): void {
  const result = repo.git(["update-index", "-z", "--index-info"], { input: Buffer.from(input, "utf8") });
  assert.equal(result.status, 0, result.stderr);
}

describe("production ownership-index subprocess behavior", () => {
  it("locks the real index, refuses drift, and preserves unrelated staged content", () => {
    const repo = new RealSdRepo({ seed: "plain" });
    const selectedPath = "hello.txt";
    const unrelatedPath = "README.md";
    const indexPath = path.join(repo.cwd, ".git", "index");
    try {
      const before = captureOwnershipIndex(repo.cwd, [selectedPath])[selectedPath]!;
      const afterOid = repo.git(["hash-object", "-w", "--stdin"], { input: Buffer.from("owned after\n") }).stdout.trim();
      const after: OwnershipIndexEntry[] = [{ ...before[0]!, oid: afterOid }];

      repo.writeFile(unrelatedPath, "independently staged\n");
      assert.equal(repo.git(["add", "--", unrelatedPath]).status, 0);
      const unrelatedBefore = captureOwnershipIndex(repo.cwd, [unrelatedPath])[unrelatedPath];
      refreshOwnershipIndex(repo.cwd, [{ path: selectedPath, index: { before, after } }]);
      assert.deepEqual(captureOwnershipIndex(repo.cwd, [selectedPath])[selectedPath], after);
      assert.deepEqual(captureOwnershipIndex(repo.cwd, [unrelatedPath])[unrelatedPath], unrelatedBefore);

      const afterBytes = fs.readFileSync(indexPath);
      refreshOwnershipIndex(repo.cwd, [{ path: selectedPath, index: { before, after } }]);
      assert.deepEqual(fs.readFileSync(indexPath), afterBytes, "already-after must be a byte-preserving no-op");

      const lockPath = `${indexPath}.lock`;
      fs.writeFileSync(lockPath, "held by another git process");
      assert.throws(
        () => refreshOwnershipIndex(repo.cwd, [{ path: selectedPath, index: { before, after } }]),
        /index\.lock/,
      );
      assert.deepEqual(fs.readFileSync(lockPath), Buffer.from("held by another git process"));
      assert.deepEqual(fs.readFileSync(indexPath), afterBytes);
      fs.unlinkSync(lockPath);

      const unrelatedActual = captureOwnershipIndex(repo.cwd, [unrelatedPath])[unrelatedPath]!;
      const modeBefore: OwnershipIndexEntry[] = [{ ...unrelatedActual[0]!, mode: "100644" }];
      const modeAfter: OwnershipIndexEntry[] = [{ ...modeBefore[0]!, oid: afterOid }];
      stageIndexInfo(repo, `100755 ${unrelatedActual[0]!.oid} 0\t${unrelatedPath}\0`);
      const modeDriftBytes = fs.readFileSync(indexPath);
      assertRecoveryRequired(
        () => refreshOwnershipIndex(repo.cwd, [{ path: unrelatedPath, index: { before: modeBefore, after: modeAfter } }]),
        unrelatedPath,
      );
      assert.deepEqual(fs.readFileSync(indexPath), modeDriftBytes);

      assert.equal(repo.git(["reset", "-q", "HEAD", "--", unrelatedPath]).status, 0);
      const stageBefore = captureOwnershipIndex(repo.cwd, [unrelatedPath])[unrelatedPath]!;
      const zeroOid = "0".repeat(stageBefore[0]!.oid.length);
      stageIndexInfo(
        repo,
        `0 ${zeroOid} 0\t${unrelatedPath}\0${stageBefore[0]!.mode} ${stageBefore[0]!.oid} 2\t${unrelatedPath}\0`,
      );
      const stageDriftBytes = fs.readFileSync(indexPath);
      assert.deepEqual(captureOwnershipIndex(repo.cwd, [unrelatedPath])[unrelatedPath]?.map((entry) => entry.stage), [2]);
      assertRecoveryRequired(
        () =>
          refreshOwnershipIndex(repo.cwd, [
            {
              path: unrelatedPath,
              index: {
                before: stageBefore,
                after: [{ ...stageBefore[0]!, oid: afterOid, stage: 0 }],
              },
            },
          ]),
        unrelatedPath,
      );
      assert.deepEqual(fs.readFileSync(indexPath), stageDriftBytes);

      assert.equal(repo.git(["reset", "-q", "HEAD", "--", unrelatedPath]).status, 0);
      const mismatchBefore = captureOwnershipIndex(repo.cwd, [selectedPath])[selectedPath]!;
      const mismatchAfter: OwnershipIndexEntry[] = [{ ...mismatchBefore[0]!, oid: afterOid }];
      repo.writeFile(selectedPath, "unexpected concurrent content\n");
      assert.equal(repo.git(["add", "--", selectedPath]).status, 0);
      repo.writeFile(unrelatedPath, "another unrelated stage\n");
      assert.equal(repo.git(["add", "--", unrelatedPath]).status, 0);
      const mismatchBytes = fs.readFileSync(indexPath);
      assertRecoveryRequired(
        () =>
          refreshOwnershipIndex(repo.cwd, [
            { path: selectedPath, index: { before: mismatchBefore, after: mismatchAfter } },
          ]),
        selectedPath,
      );
      assert.deepEqual(fs.readFileSync(indexPath), mismatchBytes);
      assert.equal(fs.existsSync(`${indexPath}.lock`), false);
      assert.equal(fs.existsSync(`${indexPath}.lock.lock`), false);
    } finally {
      repo.destroy();
    }
  });

  it("falls back for split indexes and refuses to replace a newer selected entry", () => {
    const repo = new RealSdRepo({ seed: "plain" });
    const indexPath = path.join(repo.cwd, ".git", "index");
    const selectedPath = "selected.txt";
    const hashBlob = (content: string): string => {
      const result = repo.git(["hash-object", "-w", "--stdin"], { input: Buffer.from(content, "utf8") });
      assert.equal(result.status, 0, result.stderr);
      return result.stdout.trim();
    };
    const updateCacheinfo = (oid: string): void => {
      const result = repo.git(["update-index", "--add", "--cacheinfo", `100644,${oid},${selectedPath}`]);
      assert.equal(result.status, 0, result.stderr);
    };

    try {
      const oldOid = hashBlob("old selected\n");
      const newerOid = hashBlob("newer selected\n");
      const ownedOid = hashBlob("owned replacement\n");
      updateCacheinfo(oldOid);
      assert.equal(repo.git(["update-index", "--split-index"]).status, 0);

      const before = captureOwnershipIndex(repo.cwd, [selectedPath])[selectedPath]!;
      assert.deepEqual(
        before,
        [{ mode: "100644", oid: oldOid, stage: 0 }],
        "split-index capture must include the selected entry from the shared index",
      );

      updateCacheinfo(newerOid);
      assert.equal(repo.git(["update-index", "--split-index"]).status, 0);
      const actual = captureOwnershipIndex(repo.cwd, [selectedPath])[selectedPath]!;
      assert.deepEqual(actual, [{ mode: "100644", oid: newerOid, stage: 0 }]);
      const indexBytes = fs.readFileSync(indexPath);

      assertRecoveryRequired(
        () =>
          refreshOwnershipIndex(repo.cwd, [
            {
              path: selectedPath,
              index: {
                before,
                after: [{ mode: "100644", oid: ownedOid, stage: 0 }],
              },
            },
          ]),
        selectedPath,
      );
      assert.deepEqual(captureOwnershipIndex(repo.cwd, [selectedPath])[selectedPath], actual);
      assert.deepEqual(fs.readFileSync(indexPath), indexBytes);
    } finally {
      repo.destroy();
    }
  });

  if (process.platform !== "win32") {
    it("refreshes newline-containing native paths through NUL-delimited index-info", () => {
      const repo = new RealSdRepo({ seed: "plain" });
      const newlinePath = "native\nselected.txt";
      try {
        repo.writeFile(newlinePath, "before\n");
        assert.equal(repo.git(["add", "--", newlinePath]).status, 0);
        const before = captureOwnershipIndex(repo.cwd, [newlinePath])[newlinePath]!;
        const oid = repo.git(["hash-object", "-w", "--stdin"], { input: Buffer.from("after\n") }).stdout.trim();
        const after: OwnershipIndexEntry[] = [{ ...before[0]!, oid }];
        refreshOwnershipIndex(repo.cwd, [{ path: newlinePath, index: { before, after } }]);
        assert.deepEqual(captureOwnershipIndex(repo.cwd, [newlinePath])[newlinePath], after);
      } finally {
        repo.destroy();
      }
    });
  }
});
