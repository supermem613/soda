import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import { describe, it } from "node:test";
import {
  ChildCliHarness,
  OPENED_FLATCOST_HIGH_MARK,
  OPENED_FLATCOST_LOW_MARK,
} from "./childCli.js";

const CAP_LADDER = [32, 48, 64, 96, 128, 192, 256];

// The guard is that peak heap does not scale with the untracked-file count, so
// what it needs is two points far enough apart that per-entry retention shows up
// against the lowest cap on the ladder.
//
// The upper point was 40,000, then 20,000. Seeding and deleting that many real
// files is the dominant cost of this test, and it is linear in the count.
// Suite contention on Windows pushed the 20,000 mark past the 180s default
// budget (~188s under concurrency 8 vs ~43s solo), so the mark is 10,000.
// Sensitivity: detection needs per-entry retention to push past the 32MB floor,
// so 10,000 catches a leak of roughly 3.2KB per entry where 20,000 caught
// roughly 1.6KB. Raise this back if a retention regression ever slips through.
//
// Fixture cost: a shared tiered tree is built once (prepare-tests warms it) and
// junctioned into the worktree (~ms), so the suite no longer pays ~10s of
// per-run writes plus trim.
const LOW_MARK = OPENED_FLATCOST_LOW_MARK;
const HIGH_MARK = OPENED_FLATCOST_HIGH_MARK;

async function minPassingHeapFloor(
  harness: ChildCliHarness,
  n: number,
  args: string[] = [],
): Promise<number> {
  for (const cap of CAP_LADDER) {
    const result = await harness.runOpened({ heapMb: cap, args });
    if (result.status === 0) {
      return cap;
    }
  }
  throw new Error(`no cap in [${CAP_LADDER.join(", ")}] let sd opened complete at ${n} untracked files`);
}

describe("opened streaming flat cost", { timeout: 900_000 }, () => {
  it("keeps the sd opened heap floor flat between 2,000 and 10,000 untracked files", async () => {
    // One harness, one bundle, one cached tiered fixture (junction attach).
    // HIGH is unscoped opened over low+extra; LOW is scoped opened over low/.
    // Shared template build is once per machine temp; attach is ~ms. opened
    // streams discovery without persisting auto entries on the read path, so
    // the second floor does not need resetSodaState or a destructive trim.
    const harness = ChildCliHarness.create();
    try {
      harness.buildBundle();
      fs.writeFileSync(path.join(harness.worktreeRoot, "seed.txt"), "seed\n", "utf8");
      harness.seedCommit(["seed.txt"], "seed");
      harness.adopt();
      const { lowRel } = harness.attachUntrackedTieredFixture(LOW_MARK, HIGH_MARK);

      const highFloor = await minPassingHeapFloor(harness, HIGH_MARK);
      const lowFloor = await minPassingHeapFloor(harness, LOW_MARK, [lowRel]);

      assert.equal(
        lowFloor,
        highFloor,
        `sd opened heap floor is not flat: minPassingCapMb ${lowFloor} at ${LOW_MARK} untracked files vs ${highFloor} at ${HIGH_MARK} untracked files`,
      );
    } finally {
      await harness.destroy();
    }
  });
});
