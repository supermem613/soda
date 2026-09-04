import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo } from "./harness.js";

describe("sd filelog pickaxe on MemoryPal", () => {
  it("fails loudly instead of ignoring unsupported pickaxe semantics", async () => {
    const r = new TestRepo({ seed: [["a.txt", "needle\n", "initial"]] });
    try {
      const out = await r.runSdRaw(["filelog", "-s", "needle", "a.txt"]);
      const payload = /* SAFETY: asserted as the standard error envelope. */ JSON.parse(out.stdout) as { error?: string };

      assert.deepEqual(
        {
          status: out.status,
          unsupported: payload.error?.includes("not supported by the in-memory PAL") ?? false,
        },
        { status: 1, unsupported: true },
      );
    } finally {
      r.destroy();
    }
  });

  it("rejects empty pickaxe text before reaching the PAL", async () => {
    const r = new TestRepo({ seed: [["a.txt", "needle\n", "initial"]] });
    try {
      const out = await r.runSdRaw(["filelog", "-s", "", "a.txt"]);
      const payload = /* SAFETY: asserted as the standard error envelope. */ JSON.parse(out.stdout) as { error?: string };

      assert.deepEqual(
        { status: out.status, error: payload.error },
        { status: 1, error: "soda: -s requires non-empty search text." },
      );
    } finally {
      r.destroy();
    }
  });
});
