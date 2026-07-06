// The root commit sha is immutable, so once meta.json caches firstCommitSha
// every later command must reuse it instead of re-running
// `git rev-list --max-parents=0`. That rev-list is a per-command git spawn, and
// on Windows each spawn costs ~90ms+, so skipping it speeds up every sd command.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo } from "../harness.js";
import { buildContext } from "../../../src/context.js";
import { initializeOrAdopt } from "../../../src/workspace/initialize.js";
import { testGitBackend } from "../../support/testBackend.js";

describe("context boot: root-commit sha cache", () => {
  it("reuses the cached firstCommitSha and skips the rev-list spawn on later commands", async () => {
    const r = new TestRepo({ seed: [["a.txt", "one\n", "add a"]] });
    const rootSha = r.runGit(["rev-list", "--max-parents=0", "HEAD"]).stdout.trim();
    assert.ok(rootSha.length > 0, "seed repo must have a root commit");

    // Establish the workspace once. initializeOrAdopt caches the root-commit sha
    // in meta.json, exactly as the establishing verbs do in production.
    await initializeOrAdopt(r.cwd);

    testGitBackend.drainCalls();
    const ctx = await buildContext({ cwd: r.cwd, globals: { workingDir: r.cwd } });
    // Good state: the cached, correct root sha is present on the context...
    assert.equal(ctx.meta.firstCommitSha, rootSha);
    // ...and it was served from the cache, not a fresh rev-list spawn.
    const rootRevListCalls = testGitBackend
      .drainCalls()
      .filter((args) => args.includes("rev-list") && args.includes("--max-parents=0")).length;
    assert.equal(rootRevListCalls, 0);
  });
});
