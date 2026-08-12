import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import nodeFs from "node:fs";
import path from "node:path";

import { RealSdRepo } from "../../support/realSdRepo.js";
import { runnerGitSpawnCount } from "../../support/testBackend.js";

// Plain seed must materialize a usable committed repo with zero git spawns so
// lifecycle and interlock contracts can drop init/add/commit SETUP tax.
describe("RealSdRepo plain seed", () => {
  it("materializes README on main without spawning git", () => {
    const before = runnerGitSpawnCount();
    const r = new RealSdRepo({ seed: "plain" });
    try {
      const after = runnerGitSpawnCount();
      assert.equal(after, before, "plain seed must not spawn git during construct");
      assert.equal(nodeFs.readFileSync(path.join(r.cwd, "README.md"), "utf8"), "base\n");
      assert.ok(nodeFs.existsSync(path.join(r.cwd, ".git", "refs", "heads", "main")));
      const head = nodeFs.readFileSync(path.join(r.cwd, ".git", "HEAD"), "utf8").trim();
      assert.equal(head, "ref: refs/heads/main");
      const config = nodeFs.readFileSync(path.join(r.cwd, ".git", "config"), "utf8");
      assert.match(config, /maintenance[\s\S]*auto\s*=\s*false/);
      assert.match(config, /gc[\s\S]*auto\s*=\s*0/);
    } finally {
      r.destroy();
    }
  });
});
