import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { fs } from "../../src/platform/hostFs.js";
import os from "node:os";
import path from "node:path";

import { TestRepo } from "./harness.js";

describe("default-stream push progress", () => {
  it("emits stderr status while publishing on the default stream", async () => {
    const repo = new TestRepo({ seed: [["a.txt", "base\n", "seed"]] });
    const tmp = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-push-progress-")));
    try {
      const remote = path.join(tmp, "remote.git");
      assert.equal(repo.runGit(["init", "--bare", "-b", "main", remote]).status, 0, "bare remote");
      repo.runGit(["remote", "remove", "origin"]);
      assert.equal(repo.runGit(["remote", "add", "origin", remote]).status, 0, "add origin");
      assert.equal(repo.runGit(["push", "-q", "origin", "main"]).status, 0, "seed push");

      assert.equal((await repo.runSdRaw(["opened"])).status, 0, "initialize workspace");
      repo.writeFile("a.txt", "local\n");
      const submit = await repo.runSdRaw(["submit", "-d", "local ahead"]);
      assert.equal(submit.status, 0, `local commit: ${submit.stderr || submit.stdout}`);

      const push = await repo.runSdRaw(["push"]);
      assert.equal(push.status, 0, `sd push must succeed: ${push.stderr || push.stdout}`);

      // Contract: publish work must announce itself on stderr before/while it runs.
      assert.match(
        push.stderr,
        /sd push .*publishing to origin\/main/,
        `default-stream push must emit publish progress on stderr; got ${JSON.stringify(push.stderr)}`,
      );
    } finally {
      repo.destroy();
      fs.rmSync(tmp, { recursive: true, force: true });
    }
  });
});
