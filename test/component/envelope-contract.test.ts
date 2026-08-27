// Guards the JSON envelope contract against drift between what `sd schema`
// DECLARES and what commands actually emit. The registry once declared a
// `warnings` field the formatter never produced and nothing caught it; these
// tests assert the declared key set IS exactly the emitted key set, for both a
// success and an error envelope.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { buildSchema } from "../../src/registry.js";
import { TestRepo } from "./harness.js";
import type { JsonObject } from "../../src/domain/json.js";

type DeclaredEnvelopesResultContract = { success: string[]; error: string[] };
function declaredEnvelopes(): DeclaredEnvelopesResultContract {
  type AssertionContract = {
    envelope: { successEnvelope: string[]; errorEnvelope: string[] };
  };
const schema = /* SAFETY: asserted as AssertionContract. */ buildSchema("1.0.0") as AssertionContract;
  return { success: schema.envelope.successEnvelope, error: schema.envelope.errorEnvelope };
}

describe("envelope contract: schema declaration matches actual output", () => {
  it("a success envelope has exactly the declared successEnvelope keys", async () => {
    const r = new TestRepo({ seed: [["f.txt", "x\n", "c1"]] });
    try {
      const res = await r.runSd(["opened"]);
      assert.equal(res.status, 0, res.stderr);
      const parsed = /* SAFETY: asserted as JsonObject. */ JSON.parse(res.stdout) as JsonObject;
      assert.equal(parsed.ok, true);
      const declared = declaredEnvelopes().success;
      assert.deepEqual(
        Object.keys(parsed).sort(),
        [...declared].sort(),
        `success envelope keys ${JSON.stringify(Object.keys(parsed))} must equal declared ${JSON.stringify(declared)}`,
      );
    } finally {
      r.destroy();
    }
  });

  it("an error envelope has exactly the declared errorEnvelope keys", async () => {
    const r = new TestRepo({ seed: [["f.txt", "x\n", "c1"]] });
    try {
      // A commander parse error routes through formatRawError, which always
      // sets `hint`, so every declared error key is present.
      const res = await r.runSd(["doctor", "--text"]);
      assert.notEqual(res.status, 0, "--text is not a valid flag");
      const parsed = /* SAFETY: asserted as JsonObject. */ JSON.parse(res.stdout) as JsonObject;
      assert.equal(parsed.ok, false);
      const declared = declaredEnvelopes().error;
      assert.deepEqual(
        Object.keys(parsed).sort(),
        [...declared].sort(),
        `error envelope keys ${JSON.stringify(Object.keys(parsed))} must equal declared ${JSON.stringify(declared)}`,
      );
    } finally {
      r.destroy();
    }
  });
});
