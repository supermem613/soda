import { strict as assert } from "node:assert";
import { describe, it } from "node:test";
import {
  ChildCliHarness,
  OPENED_FLATCOST_HIGH_MARK,
  OPENED_FLATCOST_LOW_MARK,
} from "./childCli.js";

const CAP_LADDER = [32, 48, 64, 96, 128, 192, 256];

// Heap floor must not scale with untracked-file count. Two marks far enough
// apart that per-entry retention exceeds the 32MB floor ladder step.
//
// Marks stay at 2k/10k. A 1k/5k trial was faster solo but ~10s under suite
// concurrency (fixture/IO contention), so it lost CI wall. Raise only with a
// measured suite-wall win.
//
// Fixture cost: prepare-tests warms a shared tiered tree; tests junction it.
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
  it(`keeps the sd opened heap floor flat between ${LOW_MARK.toLocaleString("en-US")} and ${HIGH_MARK.toLocaleString("en-US")} untracked files`, async () => {
    // One seeded harness: dual harnesses doubled template materialize cost and
    // lost the exclusive wall under measured solo runs.
    const harness = ChildCliHarness.createSeeded();
    try {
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
