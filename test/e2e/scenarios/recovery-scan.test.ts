import { strict as assert } from "node:assert";
import { fs } from "../../../src/platform/hostFs.js";
import os from "node:os";
import path from "node:path";
import { describe, it } from "node:test";
import { TestRepo } from "../harness.js";

describe("sd recovery scan", () => {
  it("inventories sidequest and shelf recovery artifacts without mutating", async () => {
    const repo = new TestRepo({ seed: [["README.md", "base\n", "seed"]] });
    const root = fs.mkdtempSync(path.join(os.tmpdir(), "soda-recovery-scan-"));
    try {
      const start = await repo.runSd(["sidequest", "start", "feat", "--root", root]);
      assert.equal(start.status, 0, start.stderr || start.stdout);
      await repo.open("edit", ["README.md"], { content: "edited\n" });
      const shelve = await repo.runSd(["shelf", "save", "default"]);
      assert.equal(shelve.status, 0, shelve.stderr || shelve.stdout);

      const scan = await repo.runSd(["recovery", "scan"]);
      assert.equal(scan.status, 0, scan.stderr || scan.stdout);
      const data = JSON.parse(scan.stdout).data as {
        sidequests: Array<{ name: string; worktreeExists: boolean; streamTip: string | null }>;
        shelves: Array<{ name: string }>;
        count: number;
      };
      assert.ok(data.sidequests.some((entry) => entry.name === "feat" && entry.worktreeExists && entry.streamTip));
      assert.ok(data.shelves.length >= 1);
      assert.ok(data.count >= 2);
    } finally {
      repo.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });
});
