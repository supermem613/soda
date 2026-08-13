import path from "node:path";
import { describe, it } from "node:test";
import { strict as assert } from "node:assert";

import { fs } from "../../src/platform/hostFs.js";
import { mutateStreams } from "../../src/workspace/streams.js";
import { TestRepo } from "./harness.js";

describe("sd merge abort under autocrlf", () => {
  it("restores merge-touched paths in the worktree's filter form", async () => {
    const repo = new TestRepo({ gitConfig: { "core.autocrlf": "true" } });
    try {
      const remote = repo.runGit(["remote", "add", "origin", "https://example.invalid/repo.git"]);
      assert.equal(remote.status, 0, `setup: git remote add: ${remote.stderr || remote.stdout}`);

      fs.writeFileSync(repo.abs("conf.txt"), "orig\r\nkeep\r\n");
      const add = repo.runGit(["add", "conf.txt"]);
      assert.equal(add.status, 0, `setup: git add: ${add.stderr || add.stdout}`);
      const commitBase = repo.runGit(["commit", "-qm", "seed"]);
      assert.equal(commitBase.status, 0, `setup: git commit: ${commitBase.stderr || commitBase.stdout}`);
      const base = repo.runGit(["rev-parse", "HEAD"]).stdout.trim();

      assert.equal(
        repo.runGit(["status", "--porcelain"]).stdout,
        "",
        "precondition: the seeded repo must be clean before the divergence is created",
      );

      fs.writeFileSync(repo.abs("conf.txt"), "AAA\r\nkeep\r\n");
      const addFeature = repo.runGit(["add", "conf.txt"]);
      assert.equal(addFeature.status, 0, `setup: git add feature-a: ${addFeature.stderr || addFeature.stdout}`);
      const commitFeature = repo.runGit(["commit", "-qm", "feature-a edit"]);
      assert.equal(commitFeature.status, 0, `setup: git commit feature-a: ${commitFeature.stderr || commitFeature.stdout}`);
      const featureA = repo.runGit(["rev-parse", "HEAD"]).stdout.trim();

      const streamTip = repo.runGit(["update-ref", "refs/sd/streams/feature-a", featureA]);
      assert.equal(streamTip.status, 0, `setup: update-ref feature-a: ${streamTip.stderr || streamTip.stdout}`);
      const reset = repo.runGit(["reset", "--hard", base]);
      assert.equal(reset.status, 0, `setup: reset to base: ${reset.stderr || reset.stdout}`);

      const stream = await repo.runSd(["stream", "create", "feature-b"]);
      assert.equal(stream.status, 0, `setup: sd stream create feature-b: ${stream.stderr || stream.stdout}`);
      await mutateStreams(path.join(repo.cwd, ".sd"), (state) => {
        state.streams["feature-a"] = { name: "feature-a", createdAt: new Date(0).toISOString(), tip: featureA };
      });

      const merge = await repo.runSd(["merge", "feature-a"]);
      assert.equal(merge.status, 0, `merge must succeed: ${merge.stderr || merge.stdout}`);
      const abort = await repo.runSd(["merge", "abort"]);
      assert.equal(abort.status, 0, `merge abort must succeed: ${abort.stderr || abort.stdout}`);

      assert.equal(
        fs.readFileSync(repo.abs("conf.txt")).toString("utf8"),
        "orig\r\nkeep\r\n",
        "merge abort must restore paths in the worktree's filter form",
      );
    } finally {
      repo.destroy();
    }
  });
});
