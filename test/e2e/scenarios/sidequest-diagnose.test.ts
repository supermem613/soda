import { strict as assert } from "node:assert";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { describe, it } from "node:test";
import { TestRepo } from "../harness.js";

describe("sd sidequest diagnose", () => {
  it("reports sidequest invariants and blackbox pull evidence", async () => {
    const repo = new TestRepo({ seed: [["README.md", "base\n", "seed"]] });
    const root = fs.mkdtempSync(path.join(os.tmpdir(), "soda-sq-diagnose-"));
    try {
      const start = await repo.runSd(["sidequest", "start", "feat", "--root", root]);
      assert.equal(start.status, 0, start.stderr || start.stdout);

      const diagnose = await repo.runSd(["sidequest", "diagnose", "feat"]);
      assert.equal(diagnose.status, 0, diagnose.stderr || diagnose.stdout);
      const data = JSON.parse(diagnose.stdout).data as Array<{
        name: string;
        stream: string;
        state: string;
        worktreeExists: boolean;
        baseSha: string;
        streamTip: string;
        staleBase: boolean;
        lastPullEventId: string | null;
      }>;
      assert.equal(data.length, 1);
      assert.equal(data[0].name, "feat");
      assert.equal(data[0].stream, "feat");
      assert.equal(data[0].state, "active");
      assert.equal(data[0].worktreeExists, true);
      assert.match(data[0].baseSha, /^[0-9a-f]{40}$/);
      assert.match(data[0].streamTip, /^[0-9a-f]{40}$/);
      assert.equal(data[0].staleBase, false);
      assert.equal(data[0].lastPullEventId, null);
    } finally {
      repo.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });
});
