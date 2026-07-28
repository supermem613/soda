import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo } from "../support/testRepo.js";

function errorEnvelope(stdout: string): { error?: string; hint?: string } {
  return JSON.parse(stdout) as { error?: string; hint?: string };
}

describe("opened-file commands reject bare directories", () => {
  it("sd assign rejects a bare directory with a dir/... hint", async () => {
    const repo = new TestRepo({
      seed: [
        ["dir/a.txt", "a\n", "seed"],
        ["root.txt", "root\n", "seed"],
      ],
    });
    try {
      await repo.open("edit", ["dir/a.txt"], { content: "A\n" });
      const result = await repo.runSd(["assign", "-c", await repo.newCl(), "dir"]);
      const envelope = errorEnvelope(result.stdout);

      assert.equal(result.status, 1, result.stdout || result.stderr);
      assert.match(envelope.error ?? "", /dir is a directory, not an opened-file selector/);
      assert.match(envelope.hint ?? "", /dir\/\.\.\./);
    } finally {
      repo.destroy();
    }
  });

  it("sd chunks rejects a bare directory with a message that reads for a single argument", async () => {
    const repo = new TestRepo({
      seed: [
        ["dir/a.txt", "a\n", "seed"],
        ["root.txt", "root\n", "seed"],
      ],
    });
    try {
      await repo.open("edit", ["dir/a.txt"], { content: "A\n" });
      const result = await repo.runSd(["chunks", "dir"]);
      const envelope = errorEnvelope(result.stdout);

      assert.equal(result.status, 1, result.stdout || result.stderr);
      assert.match(envelope.error ?? "", /dir is a directory, not an opened-file selector/);
      assert.match(envelope.hint ?? "", /dir\/\.\.\./);
    } finally {
      repo.destroy();
    }
  });

  it("sd assign still reports a mistyped literal as not opened", async () => {
    const repo = new TestRepo({
      seed: [
        ["dir/a.txt", "a\n", "seed"],
        ["root.txt", "root\n", "seed"],
      ],
    });
    try {
      await repo.open("edit", ["dir/a.txt"], { content: "A\n" });
      const result = await repo.runSd(["assign", "-c", await repo.newCl(), "roott.txt"]);
      const envelope = errorEnvelope(result.stdout);

      assert.equal(result.status, 1, result.stdout || result.stderr);
      assert.match(envelope.error ?? "", /not opened/i);
    } finally {
      repo.destroy();
    }
  });
});
