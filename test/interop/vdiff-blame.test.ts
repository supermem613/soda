import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { runGitRaw } from "../../src/platform/proc.js";
import { blameRenderedContent } from "../../src/vdiff/blame.js";

const ALL_ZERO_COMMIT = "0000000000000000000000000000000000000000";

interface WorkerResult {
  baseCommit: string;
  records: Array<{
    commit: string;
    author: string;
    date: string;
    summary: string;
    synthetic: boolean;
    allZero: boolean;
  }>;
}

function runGit(args: string[], cwd: string): string {
  const result = runGitRaw(args, { cwd });
  if (result.status !== 0) {
    throw new Error(`git ${args.join(" ")} failed: ${result.stderr || result.stdout.toString("utf8")}`);
  }
  return result.stdout.toString("utf8");
}

function runRealGitBlameProof(): WorkerResult {
  const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-vdiff-blame-")));
  const repoDir = path.join(root, "repo");
  fs.mkdirSync(repoDir, { recursive: true });
  try {
    runGit(["init", "-q"], repoDir);
    runGit(["config", "user.name", "tester"], repoDir);
    runGit(["config", "user.email", "tester@example.com"], repoDir);
    fs.writeFileSync(path.join(repoDir, "file.txt"), "alpha\nbeta\n");
    runGit(["add", "file.txt"], repoDir);
    runGit(["commit", "-qm", "base"], repoDir);
    const baseCommit = runGit(["rev-parse", "HEAD"], repoDir).trim();
    const records = blameRenderedContent("alpha-changed\nbeta\n", { cwd: repoDir, repoRelPath: "file.txt" });
    return { baseCommit, records };
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
}

describe("vdiff blame interop", () => {
  it("blames rendered content against a real git repo with synthetic all-zero records", () => {
    const { baseCommit, records } = runRealGitBlameProof();
    assert.equal(records.length, 2, "rendered content should yield one blame record per line");

    const first = records[0];
    assert.equal(first.commit, ALL_ZERO_COMMIT);
    assert.equal(first.author, "External file (--contents)");
    assert.match(first.summary, /^Version of file\.txt from .+content\.txt$/);
    assert.equal(first.synthetic, true);
    assert.equal(first.allZero, true);
    assert.ok(first.date.length > 0, "synthetic blame record should include a date");

    const second = records[1];
    assert.equal(second.commit, baseCommit);
    assert.equal(second.author, "tester");
    assert.equal(second.summary, "base");
    assert.ok(second.date.length > 0, "real blame record should include an author-time value");
    assert.equal(second.synthetic, false);
    assert.equal(second.allZero, false);
  });
});
