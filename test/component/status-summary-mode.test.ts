import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo } from "./harness.js";

describe("status summary mode", () => {
  it("sd status -s returns a summary-only envelope", async () => {
    const r = new TestRepo({ seed: [["base.txt", "base\n", "seed base"]] });
    try {
      r.writeFile("base.txt", "base edited\n");
      r.writeFile("notes.txt", "draft\n");
      assert.equal((await r.runSd(["stream", "switch", "default"])).status, 0);

      const full = /* SAFETY: asserted as { data: { summary: unknown; files?: Array<unknown>; conflicts?: Array<unknown>; caseCollisions?: Array<unknown>; diagnostics?: Array<unknown>; }; }. */ JSON.parse((await r.runSdRaw(["status"])).stdout) as {
        data: {
          summary: unknown;
          files?: Array<unknown>;
          conflicts?: Array<unknown>;
          caseCollisions?: Array<unknown>;
          diagnostics?: Array<unknown>;
        };
      };

      const sres = await r.runSdRaw(["status", "-s"]);
      const summary = /* SAFETY: asserted as { data: { summary: unknown; files?: Array<unknown>; conflicts?: Array<unknown>; caseCollisions?: Array<unknown>; diagnostics?: Array<unknown>; }; }. */ JSON.parse(sres.stdout) as {
        data: {
          summary: unknown;
          files?: Array<unknown>;
          conflicts?: Array<unknown>;
          caseCollisions?: Array<unknown>;
          diagnostics?: Array<unknown>;
        };
      };

      assert.equal(sres.status, 0);
      assert.deepEqual(summary.data.summary, full.data.summary);
      assert.ok(!("files" in summary.data), "summary mode must omit the files key entirely");
      assert.ok(!("conflicts" in summary.data), "summary mode must omit the conflicts key entirely");
      assert.ok(!("caseCollisions" in summary.data), "summary mode must omit the caseCollisions key entirely");
      assert.ok(!("diagnostics" in summary.data), "summary mode must omit the diagnostics key entirely");
      assert.deepEqual(Object.keys(summary.data), ["summary"], "summary mode payload must contain only the summary key");
    } finally {
      r.destroy();
    }
  });

});
