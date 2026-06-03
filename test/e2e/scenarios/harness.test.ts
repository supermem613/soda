import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo, distAvailable } from "../harness.js";

// Smoke test for the e2e harness itself. If this passes, the rest of the
// e2e scenarios can rely on TestRepo working correctly.
describe("harness smoke", () => {
  it("initializes a git repo and runs sd info", () => {
    if (!distAvailable()) {
      return;
    }
    const r = new TestRepo({ seed: [["README.md", "hello\n", "first"]] });
    try {
      const info = r.runSd(["info"]);
      assert.equal(info.status, 0, `sd info failed: ${info.stderr}`);
      assert.ok(info.stdout.length > 0, "sd info produced no stdout");

      const headBefore = r.runGit(["rev-parse", "HEAD"]).stdout.trim();
      assert.match(headBefore, /^[0-9a-f]{40}$/);

      const headAfter = r.externalCommit("b.txt", "b\n", "second");
      assert.notEqual(headBefore, headAfter, "external commit should advance HEAD");
    } finally {
      r.destroy();
    }
  });

  it("sandboxes HOME so each repo gets its own ~/.sd/", () => {
    if (!distAvailable()) {
      return;
    }
    const a = new TestRepo({ seed: [["a.txt", "a\n", "init"]] });
    const b = new TestRepo({ seed: [["b.txt", "b\n", "init"]] });
    try {
      a.runSd(["info"]);
      b.runSd(["info"]);
      assert.notEqual(a.home, b.home);
    } finally {
      a.destroy();
      b.destroy();
    }
  });
});
