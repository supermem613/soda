import { strict as assert } from "node:assert";
import { describe, it } from "node:test";
import { TestRepo } from "../harness.js";
import { failNextRealIndexWrites } from "../../support/memorypal/backend.js";

describe("submit index refresh under transient index-lock contention", () => {
  it("retries the post-commit refresh and leaves no phantom when a real-index write transiently fails", async () => {
    const repo = new TestRepo({ seed: [["a.txt", "base\n", "seed"]] });
    try {
      const open = await repo.open("edit", ["a.txt"], { content: "changed\n" });
      assert.equal(open.status, 0, open.stderr || open.stdout);

      // Model a concurrent git process holding .git/index.lock for the first
      // post-commit write to the user's real index. The submit commit is durable
      // by then, so the refresh must retry and settle the index rather than
      // silently leave the pre-submit blob (which surfaced as a phantom
      // opened/dirty file in the field).
      failNextRealIndexWrites(1);

      const submit = await repo.runSd(["submit", "-d", "submit under transient index lock"]);
      assert.equal(submit.status, 0, submit.stderr || submit.stdout);

      // The submitted path's real .git/index entry now equals the committed blob,
      // so git sees the repo clean with no residual staged/opened edit for a.txt.
      const status = await repo.runGit(["status", "--porcelain"]);
      assert.equal(
        status.stdout.trim(),
        "",
        `worktree must be clean after submit, got: ${JSON.stringify(status.stdout)}`,
      );
    } finally {
      failNextRealIndexWrites(0);
      repo.destroy();
    }
  });
});
