// Unit tests for finishCleanup: the pure PruneOutcome -> finish-receipt classifier.
//
// These pin the three-way cleanup mapping and require leaseFailed to carry a
// non-empty machine-readable reason so a finishing sidequest is never silent.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { finishCleanup } from "../../src/commands/sidequest.js";
import { runtimeTypeName } from "../../src/domain/runtime-type.js";

describe("finishCleanup", () => {
  it("maps a removed husk to a pruned cleanup with no reason", () => {
    const result = finishCleanup("removed");
    assert.equal(result.cleanup, "pruned");
    assert.equal(result.reason, null);
  });

  it("maps a pinned husk to an orphaned cleanup with no reason", () => {
    const result = finishCleanup("orphaned");
    assert.equal(result.cleanup, "orphaned");
    assert.equal(result.reason, null);
  });

  it("maps a lease failure to a finishing cleanup with a non-empty reason", () => {
    const result = finishCleanup("leaseFailed");
    assert.equal(result.cleanup, "finishing");
    assert.equal(runtimeTypeName(result.reason), "string");
    assert.ok((result.reason ?? "").length > 0, "finishing cleanup must carry a machine-readable reason");
  });
});
