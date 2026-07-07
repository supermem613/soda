import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo, distAvailable } from "./harness.js";

// Smoke test for the component harness itself. If this passes, the rest of the
// component scenarios can rely on TestRepo working correctly.
describe("harness smoke", () => {
  it("initializes a git repo and runs sd status", async () => {
    if (!distAvailable()) {
      return;
    }
    const r = new TestRepo({ seed: [["README.md", "hello\n", "first"]] });
    try {
      const out = await r.runSd(["status"]);
      assert.equal(out.status, 0, `sd status failed: ${out.stderr}`);
      assert.ok(out.stdout.length > 0, "sd status produced no stdout");

      const headBefore = r.runGit(["rev-parse", "HEAD"]).stdout.trim();
      assert.match(headBefore, /^[0-9a-f]{40}$/);

      const headAfter = r.externalCommit("b.txt", "b\n", "second");
      assert.notEqual(headBefore, headAfter, "external commit should advance HEAD");
    } finally {
      r.destroy();
    }
  });

  it("sandboxes HOME so each repo gets its own ~/.sd/", async () => {
    if (!distAvailable()) {
      return;
    }
    const a = new TestRepo({ seed: [["a.txt", "a\n", "init"]] });
    const b = new TestRepo({ seed: [["b.txt", "b\n", "init"]] });
    try {
      await a.runSd(["status"]);
      await b.runSd(["status"]);
      assert.notEqual(a.home, b.home);
    } finally {
      a.destroy();
      b.destroy();
    }
  });
});
