import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import nodeFs from "node:fs";
import os from "node:os";
import path from "node:path";

import { RealSdRepo } from "../../support/realSdRepo.js";

// Real-git contract: soda routes its own git calls through an empty
// core.hooksPath so no repo hook fires on internal operations. git runs any
// hook script it finds in that directory, so a stray hook there silently
// defeats the bypass and makes every internal checkout pay that hook's cost.
// `git lfs install` is a common source: it drops post-checkout, post-commit,
// post-merge, and pre-push scripts into hooks directories, and once those land
// in soda's shared temp hooks dir every sd git call fans out into git-lfs.
//
// This guard proves soda clears the directory before handing it to git: after
// a stray hook is seeded, a single sd git operation must leave the directory
// empty.
describe("soda's internal git hooks directory stays empty", () => {
  it("clears a stray hook script before running an internal git operation", async () => {
    const hooksDir = path.join(os.tmpdir(), "soda-no-git-hooks");
    nodeFs.mkdirSync(hooksDir, { recursive: true });
    const strayHook = path.join(hooksDir, "post-checkout");
    nodeFs.writeFileSync(strayHook, "#!/bin/sh\nexit 3\n");
    // Precondition: the stray hook is really present before soda runs git, so a
    // regression that stops clearing would leave it in place and fail below.
    assert.equal(nodeFs.existsSync(strayHook), true, "precondition: the stray hook must exist before the sd git call");

    const r = new RealSdRepo();
    try {
      r.commit("file.txt", "hello\n", "seed");
      // Any sd command that spawns git through the trusted route exercises the
      // empty-hooks guarantee.
      const status = await r.runSd(["status"]);
      assert.equal(status.status, 0, status.stderr || status.stdout);

      const remaining = nodeFs.readdirSync(hooksDir);
      assert.deepEqual(
        remaining,
        [],
        `soda must leave its internal hooks directory empty; found: ${remaining.join(", ")}`,
      );
    } finally {
      r.destroy();
    }
  });
});
