import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable() || "requires production self-update subprocess; default tests are subprocess-free";

describe("update", () => {
  it("reports the self-update no-op result when this install is already current", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const child = await r.runSd(["update"]);
      assert.equal(child.status, 0, child.stderr || child.stdout);
      const envelope = JSON.parse(child.stdout) as { ok: boolean; command: string; data?: { repoRoot?: string; alreadyUpToDate?: boolean; installed?: boolean; built?: boolean } };
      assert.equal(envelope.ok, true);
      assert.equal(envelope.command, "update");
      assert.equal(typeof envelope.data?.repoRoot, "string");
      assert.equal(envelope.data?.alreadyUpToDate, true);
      assert.equal(envelope.data?.installed, false);
      assert.equal(envelope.data?.built, false);
    } finally {
      r.destroy();
    }
  });
});
