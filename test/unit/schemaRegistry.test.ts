import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { SodaError } from "../../src/errors.js";
import { assertRegisteredPersistentWriteTarget } from "../../src/workspace/schemaRegistry.js";

describe("persistent state registry", () => {
  it("persistent state registry rejects unregistered durable stores", () => {
    assert.throws(
      () => assertRegisteredPersistentWriteTarget([], "/tmp/unregistered-durable-store.json", {}),
      (error: unknown) => {
        assert.ok(error instanceof SodaError, "expected a doctor-friendly SodaError");
        assert.match(error.sdMessage, /persistent state registry rejected unregistered durable store/i);
        assert.ok(typeof error.hint === "string" && /doctor/i.test(error.hint), "expected a doctor-oriented hint");
        return true;
      },
    );
  });
});
