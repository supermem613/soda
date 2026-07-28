import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import { describe, it } from "node:test";
import { ChildCliHarness } from "./childCli.js";

const CAP_LADDER = [32, 48, 64, 96, 128, 192, 256];

describe("opened streaming flat cost", { timeout: 900_000 }, () => {
  it("keeps the sd opened heap floor flat between 2,000 and 40,000 untracked files", async () => {
    const measured: Record<number, number> = {};

    for (const n of [2000, 40000]) {
      const harness = ChildCliHarness.create();
      try {
        harness.buildBundle();
        fs.writeFileSync(path.join(harness.worktreeRoot, "seed.txt"), "seed\n", "utf8");
        harness.seedCommit(["seed.txt"], "seed");
        harness.adopt();
        await harness.seedUntracked(n);

        let floor: number | undefined;
        for (const cap of CAP_LADDER) {
          const result = await harness.runOpened({ heapMb: cap });
          if (result.status === 0) {
            floor = cap;
            break;
          }
        }
        assert.ok(
          floor !== undefined,
          `no cap in [${CAP_LADDER.join(", ")}] let sd opened complete at ${n} untracked files`,
        );
        measured[n] = floor;
      } finally {
        await harness.destroy();
      }
    }

    assert.equal(
      measured[2000],
      measured[40000],
      `sd opened heap floor is not flat: minPassingCapMb ${measured[2000]} at 2,000 untracked files vs ${measured[40000]} at 40,000 untracked files`,
    );
  });
});
