import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import { describe, it } from "node:test";
import { ChildCliHarness } from "./childCli.js";

const CAP_LADDER = [32, 48, 64, 96, 128, 192, 256];

// The guard is that peak heap does not scale with the untracked-file count, so
// what it needs is two points far enough apart that per-entry retention shows up
// against the lowest cap on the ladder.
//
// The upper point was 40,000. Seeding and deleting that many real files is the
// dominant cost of this test, and it is linear in the count, so halving it
// halves the test. The cost is sensitivity: detection needs per-entry retention
// to push past the 32MB floor, so 20,000 catches a leak of roughly 1.6KB per
// entry where 40,000 caught roughly 800 bytes. Raise this back if a
// retention regression ever slips through.
const LOW_MARK = 2_000;
const HIGH_MARK = 20_000;

describe("opened streaming flat cost", { timeout: 900_000 }, () => {
  it("keeps the sd opened heap floor flat between 2,000 and 20,000 untracked files", async () => {
    const measured: Record<number, number> = {};

    // Each mark gets its own harness on purpose. Reusing one would leave warm
    // .sd state behind from the first measurement and confound the second.
    for (const n of [LOW_MARK, HIGH_MARK]) {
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
      measured[LOW_MARK],
      measured[HIGH_MARK],
      `sd opened heap floor is not flat: minPassingCapMb ${measured[LOW_MARK]} at ${LOW_MARK} untracked files vs ${measured[HIGH_MARK]} at ${HIGH_MARK} untracked files`,
    );
  });
});
