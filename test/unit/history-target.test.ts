import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { readBatchedBlobContents } from "../../src/diff/historyTarget.js";
import { runGitRaw } from "../../src/platform/proc.js";
import { removeTempDir } from "../support/temp.js";

function runGit(cwd: string, args: string[]): void {
  const result = runGitRaw(args, { cwd });
  assert.equal(result.status, 0, result.stderr);
}

describe("batched history-target blob lookup", () => {
  it("returns blob bytes for existing paths and null for missing paths", async () => {
    const repoRoot = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-history-target-")));
    try {
      runGit(repoRoot, ["init"]);
      runGit(repoRoot, ["config", "--local", "user.name", "tester"]);
      runGit(repoRoot, ["config", "--local", "user.email", "tester@example.invalid"]);
      fs.writeFileSync(path.join(repoRoot, "a.txt"), "alpha\n");
      fs.mkdirSync(path.join(repoRoot, "dir"), { recursive: true });
      fs.writeFileSync(path.join(repoRoot, "dir", "bin.dat"), Buffer.from([0, 1, 2, 255]));
      runGit(repoRoot, ["add", "."]);
      runGit(repoRoot, ["commit", "-qm", "seed"]);

      const result = await readBatchedBlobContents(repoRoot, "HEAD", ["a.txt", "missing.txt", "dir/bin.dat"]);

      assert.deepEqual(result.get("a.txt"), Buffer.from("alpha\n"));
      assert.equal(result.get("missing.txt"), null);
      assert.deepEqual(result.get("dir/bin.dat"), Buffer.from([0, 1, 2, 255]));
    } finally {
      removeTempDir(repoRoot);
    }
  });
});
