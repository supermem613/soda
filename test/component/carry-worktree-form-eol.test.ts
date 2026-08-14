import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import path from "node:path";
import { fs } from "../../src/platform/hostFs.js";
import { TestRepo } from "../support/testRepo.js";

function assertGitOk(result: { status: number; stdout: string; stderr: string }, context: string): void {
  assert.equal(result.status, 0, `${context}\n${result.stderr || result.stdout}`);
}

function writeFixture(repo: TestRepo, relpath: string, content: string): void {
  fs.writeFileSync(path.join(repo.cwd, relpath), content, "utf8");
}

function readFixture(repo: TestRepo, relpath: string): string {
  return fs.readFileSync(path.join(repo.cwd, relpath)).toString("utf8");
}

function commitFixture(repo: TestRepo, relpath: string, content: string, message: string): void {
  writeFixture(repo, relpath, content);
  assertGitOk(repo.runGit(["add", relpath]), `git add ${relpath}`);
  assertGitOk(repo.runGit(["commit", "-qm", message]), `git commit ${message}`);
}

describe("stream carry keeps pending work in the worktree's checkout form", () => {
  it("carries a pending CRLF edit across a stream rebase without losing or mangling it", async () => {
    const r = new TestRepo({ gitConfig: { "core.autocrlf": "true" } });
    try {
      assertGitOk(r.runGit(["config", "user.email", "test@example.com"]), "set git user.email");
      assertGitOk(r.runGit(["config", "user.name", "Test User"]), "set git user.name");

      const remote = path.join(r.home, "origin.git");
      assertGitOk(r.runGit(["init", "--bare", remote]), `init bare remote ${remote}`);
      assertGitOk(r.runGit(["remote", "add", "origin", remote]), `add remote origin ${remote}`);

      commitFixture(r, "base.txt", "L1\r\n", "seed base");
      commitFixture(r, "carry.txt", "1\r\n2\r\n3\r\n4\r\n5\r\n", "seed carry");
      assertGitOk(r.runGit(["branch", "-M", "main"]), "rename default branch to main");
      assertGitOk(r.runGit(["push", "-u", "origin", "main"]), "push initial main to origin");

      const stream = await r.runSd(["stream", "create", "feature-x"]);
      assert.equal(stream.status, 0, `setup: sd stream create feature-x: ${stream.stderr || stream.stdout}`);

      writeFixture(r, "base.txt", "L1\r\nSTREAM\r\n");
      const openStream = await r.runSd(["assign", "-c", "default", "base.txt"]);
      assert.equal(openStream.status, 0, `setup: sd assign base.txt: ${openStream.stderr || openStream.stdout}`);
      const streamCommit = await r.runSd(["submit", "-d", "stream edit"]);
      assert.equal(streamCommit.status, 0, `setup: sd submit stream edit: ${streamCommit.stderr || streamCommit.stdout}`);

      const toDefault = await r.runSd(["stream", "switch", "default"]);
      assert.equal(toDefault.status, 0, `setup: sd stream switch default: ${toDefault.stderr || toDefault.stdout}`);

      writeFixture(r, "carry.txt", "1\r\n2\r\n3\r\n4\r\nFIVE\r\n");
      const openMain = await r.runSd(["assign", "-c", "default", "carry.txt"]);
      assert.equal(openMain.status, 0, `setup: sd assign carry.txt: ${openMain.stderr || openMain.stdout}`);
      const mainCommit = await r.runSd(["submit", "-d", "main edit"]);
      assert.equal(mainCommit.status, 0, `setup: sd submit main edit: ${mainCommit.stderr || mainCommit.stdout}`);
      assertGitOk(r.runGit(["push", "origin", "main"]), "push main edit to origin");

      const backToStream = await r.runSd(["stream", "switch", "feature-x"]);
      assert.equal(backToStream.status, 0, `setup: sd stream create feature-x again: ${backToStream.stderr || backToStream.stdout}`);

      writeFixture(r, "carry.txt", "ONE\r\n2\r\n3\r\n4\r\n5\r\n");
      assert.equal(
        readFixture(r, "carry.txt"),
        "ONE\r\n2\r\n3\r\n4\r\n5\r\n",
        "setup: the pending edit is written in the worktree's CRLF form",
      );

      const pull = await r.runSd(["pull"]);
      assert.equal(pull.status, 0, `sd pull must carry pending work across the rebase: ${pull.stderr || pull.stdout}`);

      const carried = readFixture(r, "carry.txt");
      assert.ok(!carried.includes("<<<<<<<"), `a pending edit on a different line than the incoming change must not conflict; got ${JSON.stringify(carried)}`);
      assert.equal(
        carried,
        "ONE\r\n2\r\n3\r\n4\r\nFIVE\r\n",
        "the carried edit and the incoming change must both survive, in CRLF checkout form",
      );
    } finally {
      r.destroy();
    }
  });
});
