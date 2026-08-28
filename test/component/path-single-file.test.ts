import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo } from "../support/testRepo.js";

function errorText(stdout: string): string {
  const parsed = /* SAFETY: asserted as { error?: string; hint?: string }. */ JSON.parse(stdout) as { error?: string; hint?: string };
  return `${parsed.error ?? ""}\n${parsed.hint ?? ""}`;
}

describe("single-file path policy", () => {
  it("rejects selectors for commands that require one concrete repo file", async () => {
    const repo = new TestRepo({ seed: [["a.txt", "base\n", "seed"]] });
    try {
      await repo.open("edit", ["a.txt"], { content: "changed\n" });
      const cases = [
        ["chunk", "-c", "split", ".:1-1"],
        ["resolve", "."],
        ["resolve", "..."],
        ["materialize", "."],
        ["materialize", "..."],
      ];

      for (const args of cases) {
        const result = await repo.runSd(args);
        assert.notEqual(result.status, 0, args.join(" "));
        assert.match(errorText(result.stdout), /one concrete file/);
      }
    } finally {
      repo.destroy();
    }
  });

  it("keeps concrete repo file paths working", async () => {
    const repo = new TestRepo({ seed: [["a.txt", "base\n", "seed"]] });
    try {
      await repo.open("edit", ["a.txt"], { content: "changed\n" });
      const cl = await repo.newCl("split");
      const chunk = await repo.runSd(["chunk", "-c", cl, "a.txt:1-1"]);
      assert.equal(chunk.status, 0, chunk.stdout || chunk.stderr);

      const materialize = await repo.runSd(["materialize", "a.txt", "-c", cl]);
      assert.equal(materialize.status, 0, materialize.stdout || materialize.stderr);
    } finally {
      repo.destroy();
    }
  });
});
