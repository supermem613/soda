import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo } from "../support/testRepo.js";

function errorEnvelope(stdout: string): { error?: string; hint?: string } {
  return /* SAFETY: asserted as { error?: string; hint?: string }. */ JSON.parse(stdout) as { error?: string; hint?: string };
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
      assert.match(envelope.error ?? "", /dir is a directory, not a file selector/);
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
      assert.match(envelope.error ?? "", /dir is a directory, not a file selector/);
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

  it("sd assign accepts a depot-form opened file literal", async () => {
    const repo = new TestRepo({
      seed: [
        ["dir/a.txt", "a\n", "seed"],
        ["root.txt", "root\n", "seed"],
      ],
    });
    try {
      await repo.open("edit", ["dir/a.txt"], { content: "A\n" });
      const result = await repo.runSd(["assign", "-c", await repo.newCl(), "//depot/dir/a.txt"]);
      const envelope = /* SAFETY: asserted as { data?: Array<{ path?: string }> }. */ JSON.parse(result.stdout) as { data?: Array<{ path?: string }> };

      assert.equal(result.status, 0, result.stdout || result.stderr);
      assert.deepEqual((envelope.data ?? []).map((entry) => entry.path), ["dir/a.txt"]);
    } finally {
      repo.destroy();
    }
  });

  it("sd diff range pathspec rejects a bare directory with generic selector wording", async () => {
    const repo = new TestRepo({ seed: [["root.txt", "root\n", "seed"]] });
    try {
      repo.writeFile("dir/a.txt", "a\n");
      repo.runGit(["add", "dir/a.txt"]);
      repo.runGit(["commit", "-qm", "add-dir"]);
      const result = await repo.runSd(["diff", "-i", "HEAD~1", "-t", "HEAD", "dir"]);
      const envelope = errorEnvelope(result.stdout);

      assert.equal(result.status, 1, result.stdout || result.stderr);
      assert.match(envelope.error ?? "", /dir is a directory, not a file selector/);
      assert.match(envelope.hint ?? "", /dir\/\.\.\./);
    } finally {
      repo.destroy();
    }
  });
});
