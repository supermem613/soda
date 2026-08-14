import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo } from "./harness.js";

describe("status summary mode perf", () => {
  it("keeps summary envelopes compact at 500 files", async () => {
    const r = new TestRepo({ seed: [["base.txt", "base\n", "seed base"]] });
    try {
      for (let i = 0; i < 500; i++) {
        r.writeFile(`u${i}.txt`, "x\n");
      }

      // MemoryPal status does not need a stream switch; the ratio is pure payload size.
      const fullRes = await r.runSdRaw(["status"]);
      const summRes = await r.runSdRaw(["status", "-s"]);

      assert.equal(fullRes.status, 0);
      assert.equal(summRes.status, 0);

      const full = fullRes.stdout;
      const summ = summRes.stdout;
      const fullPayload = JSON.parse(full);
      const summPayload = JSON.parse(summ);
      const ratio = summ.length / full.length;

      console.log(`summary-length-ratio full=${full.length} summ=${summ.length} ratio=${ratio.toFixed(6)}`);

      assert.ok(
        summ.length <= full.length * 0.25,
        `summary length ${summ.length} exceeded 25% of full length ${full.length}`,
      );
      assert.equal(
        summPayload.data.summary.opened,
        fullPayload.data.summary.opened,
        "summary opened count diverged between modes",
      );
    } finally {
      r.destroy();
    }
  });
});
