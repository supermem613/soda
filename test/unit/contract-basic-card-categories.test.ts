import assert from "node:assert/strict";
import { test } from "node:test";

test("relocated and residual basic Git card contracts have no product steps", async () => {
  const cards = await import("../contracts/git/basic-contract-cards.js");
  const contracts = [
    cards.basicBlameContract,
    cards.basicConflictContract,
    cards.basicExecBitContract,
    cards.basicMergeRevertContract,
    cards.basicMinimalContract,
    cards.basicPhantomContract,
    cards.basicSideEffectContract,
    cards.basicStagedDiffContract,
    cards.basicStatusTrackedFileContract,
  ];
  const productSteps = contracts.flatMap((contract) =>
    contract.steps
      .filter((step) => step.category === "product")
      .map((step) => contract.id + "/" + step.id),
  );
  assert.deepEqual(
    productSteps,
    [],
    "basic cards cannot contain product steps: " + productSteps.join(", "),
  );
});
