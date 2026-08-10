// MemoryPal/unit home for basic-* cards after MOVE-all deleted production wrappers.
import { strict as assert } from "node:assert";
import { describe, it } from "node:test";

describe("basic manifest cards live outside the production PAL lane", () => {
  it("exports the relocated basic contracts from basic-contract-cards", async () => {
    const cards = await import("../contracts/git/basic-contract-cards.js");
    const relocated = [
      cards.basicBlameContract,
      cards.basicConflictContract,
      cards.basicExecBitContract,
      cards.basicMergeRevertContract,
      cards.basicMinimalContract,
      cards.basicSideEffectContract,
      cards.basicStagedDiffContract,
      cards.basicStatusTrackedFileContract,
    ];
    for (const contract of relocated) {
      assert.equal(typeof contract, "object");
      assert.ok(contract && typeof contract === "object" && "id" in contract);
    }
  });
});
