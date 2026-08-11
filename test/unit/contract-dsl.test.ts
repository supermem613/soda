import assert from "node:assert/strict";
import { existsSync } from "node:fs";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const futureModules = {
  types: new URL("../contracts/dsl/types.js", import.meta.url),
  defineContract: new URL("../contracts/dsl/defineContract.js", import.meta.url),
  contractCoverage: new URL("../support/contractCoverage.js", import.meta.url),
};

function moduleExists(moduleUrl: URL): boolean {
  const jsPath = fileURLToPath(moduleUrl);
  const tsPath = jsPath.replace(/\.js$/i, ".ts");
  return existsSync(jsPath) || existsSync(tsPath);
}

test("contract DSL requires reviewed semantic provenance", async () => {
  for (const moduleUrl of Object.values(futureModules)) {
    assert.equal(
      moduleExists(moduleUrl),
      true,
      "contract DSL module should exist and enforce reviewed provenance",
    );
  }

  const { CALL_CATEGORIES, PARAMETER_ROLES } = await import(futureModules.types.href);
  const { defineContract } = await import(futureModules.defineContract.href);
  const {
    withContractCallProvenance,
    currentContractCallProvenance,
  } = await import(futureModules.contractCoverage.href);

  assert.deepEqual(CALL_CATEGORIES, ["setup", "product", "asserted", "observation"]);
  assert.deepEqual(PARAMETER_ROLES, ["incidental", "generated", "semantic", "facet"]);

  const contract = defineContract({
    id: "contract.reviewed-provenance",
    steps: [
      {
        id: "step.setup",
        calls: [
          {
            category: "setup",
            parameters: [{ name: "workspace", role: "incidental", value: "fixture" }],
          },
        ],
        dependsOn: [],
      },
      {
        id: "step.product",
        calls: [
          {
            category: "product",
            parameters: [{ name: "generatedId", role: "generated", value: "id-1" }],
          },
        ],
        dependsOn: ["step.setup"],
      },
      {
        id: "step.asserted",
        calls: [
          {
            category: "asserted",
            parameters: [{ name: "meaning", role: "semantic", value: "reviewed" }],
          },
        ],
        dependsOn: ["step.product"],
      },
      {
        id: "step.observation",
        calls: [
          {
            category: "observation",
            parameters: [{ name: "view", role: "facet", value: "summary" }],
          },
        ],
        dependsOn: ["step.asserted"],
      },
    ],
    obligations: [
      {
        id: "obligation.provenance",
        stepId: "step.asserted",
        description: "semantic calls carry reviewed provenance",
      },
    ],
  });

  assert.equal(contract.id, "contract.reviewed-provenance");
  assert.deepEqual(
    contract.steps.map((step: { id: string }) => step.id),
    ["step.setup", "step.product", "step.asserted", "step.observation"],
  );
  assert.deepEqual(
    contract.obligations.map((obligation: { id: string }) => obligation.id),
    ["obligation.provenance"],
  );

  assert.throws(
    () =>
      defineContract({
        id: "contract.duplicate-ids",
        steps: [{ id: "step.same", calls: [], dependsOn: [] }],
        obligations: [
          {
            id: "step.same",
            stepId: "step.same",
            description: "duplicate ids are rejected",
          },
        ],
      }),
    /unique contract, step, and obligation ids/,
  );
  assert.throws(
    () =>
      defineContract({
        ...contract,
        steps: [
          ...contract.steps,
          {
            id: "step.missing-dependency",
            calls: [],
            dependsOn: ["step.unknown"],
          },
        ],
      }),
    /unknown dependency/,
  );

  assert.equal(currentContractCallProvenance(), null);
  const provenance = Object.freeze({
    contractId: contract.id,
    stepId: "step.asserted",
    obligationId: "obligation.provenance",
    reviewer: "semantic-review",
  });

  const syncResult = withContractCallProvenance(provenance, () => {
    assert.deepEqual(currentContractCallProvenance(), provenance);
    return "sync";
  });
  assert.equal(syncResult, "sync");
  assert.equal(currentContractCallProvenance(), null);

  const asyncResult = await withContractCallProvenance(provenance, async () => {
    assert.deepEqual(currentContractCallProvenance(), provenance);
    await Promise.resolve();
    assert.deepEqual(currentContractCallProvenance(), provenance);
    return "async";
  });
  assert.equal(asyncResult, "async");
  assert.equal(currentContractCallProvenance(), null);
});
