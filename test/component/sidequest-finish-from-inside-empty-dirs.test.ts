import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { fs } from "../../src/platform/hostFs.js";
import os from "node:os";
import path from "node:path";
import { TestRepo } from "./harness.js";

function mkRoot(): string {
  return fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-sidequest-from-inside-emptydir-")));
}

describe("sd sidequest finish from-inside directory hygiene", () => {
  it("leaves the origin worktree free of directory husks after a from-inside finish", async () => {
    const r = new TestRepo({
      seed: [
        ["skills/kept/keep.md", "keep\n", "c1"],
        ["skills/retired/old.md", "old\n", "c2"],
      ],
    });
    const root = mkRoot();
    try {
      const start = await r.runSd(["sidequest", "start", "retire", "-r", root]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (/* SAFETY: asserted as { data: Array<{ path?: string }> }. */ JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

      fs.rmSync(path.join(sqPath, "skills", "retired", "old.md"));
      const sqSubmit = await r.runSdIn(sqPath, ["submit", "-d", "retire the old skill"]);
      assert.equal(sqSubmit.status, 0, `sidequest submit failed: ${sqSubmit.stderr || sqSubmit.stdout}`);

      const finish = await r.runSdIn(sqPath, ["sidequest", "finish", "retire"]);
      assert.equal(finish.status, 0, `finish failed: ${finish.stderr || finish.stdout}`);

      const tracked = r.runGit(["ls-tree", "-r", "--name-only", "HEAD"]);
      assert.equal(tracked.status, 0, tracked.stderr);
      const treeDirs = [
        ...new Set(
          tracked.stdout
            .split("\n")
            .map((l) => l.trim())
            .filter((l) => l.startsWith("skills/"))
            .map((l) => l.slice("skills/".length).split("/")[0]),
        ),
      ].sort();
      assert.deepEqual(treeDirs, ["kept"], "test setup: the fold's tree keeps exactly one skills subdirectory");

      const worktreeDirs = fs
        .readdirSync(path.join(r.cwd, "skills"), { withFileTypes: true })
        .filter((e) => e.isDirectory())
        .map((e) => e.name)
        .sort();
      assert.deepEqual(worktreeDirs, treeDirs, "the origin worktree's skills subdirectories match the fold's tree after a from-inside finish");
    } finally {
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });
});
