import { existsSync } from "node:fs";
import assert from "node:assert/strict";
import test from "node:test";
import type { ContractManifestContract } from "../contracts/dsl/manifest.js";
import { currentContractCallProvenance } from "../support/contractCoverage.js";

const contractId = "manifest-runtime-oracle";
const reviewer = "reviewer@example.test";
const sourceFile = "test/unit/contract-dsl-runtime.test.ts";
const sourceTest = "manifest contracts execute with reviewed provenance";

function makeManifest(
  steps: ContractManifestContract["steps"],
): ContractManifestContract {
  return {
    id: contractId,
    source: { file: sourceFile, test: sourceTest },
    steps,
  };
}

function makeStep(
  id: string,
  category: ContractManifestContract["steps"][number]["category"],
  line: number,
  dependsOn: string[],
): ContractManifestContract["steps"][number] {
  return {
    id,
    category,
    source: {
      file: sourceFile,
      line,
      evidence: `${category} handler`,
    },
    fixtureId: `${contractId}:${id}`,
    parameters: [],
    facets: category === "observation" ? ["observed"] : [],
    dependsOn,
    obligations: [`${contractId}:${id}`],
  };
}

const manifest = makeManifest([
  makeStep("step.setup", "setup", 31, []),
  makeStep("step.product", "product", 32, ["step.setup"]),
  makeStep("step.asserted", "asserted", 33, ["step.product"]),
  makeStep("step.observation", "observation", 34, ["step.asserted"]),
]);

test("manifest contracts execute with reviewed provenance", async (t) => {
  assert.ok(
    existsSync("test/contracts/dsl/runtime.ts") || existsSync("test/contracts/dsl/runtime.js"),
    "contract DSL runtime should exist",
  );

  const { runManifestContract } = await import("../contracts/dsl/runtime.js");
  await t.test("runs ordered steps in sync and async provenance scopes", async () => {
    const order: string[] = [];
    const provenance: unknown[] = [];

    const result = await runManifestContract(manifest, {
      "step.setup": () => {
        order.push("step.setup");
        provenance.push(currentContractCallProvenance());
      },
      "step.product": async () => {
        order.push("step.product");
        provenance.push(currentContractCallProvenance());
        await Promise.resolve();
        assert.deepEqual(currentContractCallProvenance(), {
          contractId,
          stepId: "step.product",
          obligationId: `${contractId}:step.product`,
          reviewer,
        });
      },
      "step.asserted": () => {
        order.push("step.asserted");
        provenance.push(currentContractCallProvenance());
      },
      "step.observation": async () => {
        order.push("step.observation");
        provenance.push(currentContractCallProvenance());
        await Promise.resolve();
        assert.deepEqual(currentContractCallProvenance(), {
          contractId,
          stepId: "step.observation",
          obligationId: `${contractId}:step.observation`,
          reviewer,
        });
      },
    }, { reviewer });

    assert.deepEqual(order, [
      "step.setup",
      "step.product",
      "step.asserted",
      "step.observation",
    ]);
    assert.deepEqual(provenance, [
      {
        contractId,
        stepId: "step.setup",
        obligationId: `${contractId}:step.setup`,
        reviewer,
      },
      {
        contractId,
        stepId: "step.product",
        obligationId: `${contractId}:step.product`,
        reviewer,
      },
      {
        contractId,
        stepId: "step.asserted",
        obligationId: `${contractId}:step.asserted`,
        reviewer,
      },
      {
        contractId,
        stepId: "step.observation",
        obligationId: `${contractId}:step.observation`,
        reviewer,
      },
    ]);
    assert.deepEqual(result, [
      "step.setup",
      "step.product",
      "step.asserted",
      "step.observation",
    ]);
    assert.equal(currentContractCallProvenance(), null);
  });

  await t.test("rejects missing and extra handlers", async () => {
    const missing = {
      "step.setup": () => undefined,
      "step.product": () => undefined,
      "step.asserted": () => undefined,
    };
    await assert.rejects(async () => {
      await runManifestContract(manifest, missing, { reviewer });
    });

    const extra = {
      "step.setup": () => undefined,
      "step.product": () => undefined,
      "step.asserted": () => undefined,
      "step.observation": () => undefined,
      "step.unlisted": () => undefined,
    };
    await assert.rejects(async () => {
      await runManifestContract(manifest, extra, { reviewer });
    });
    assert.equal(currentContractCallProvenance(), null);
  });

  await t.test("rejects a dependency that is not yet satisfied", async () => {
    const events: string[] = [];
    const unsatisfied = makeManifest([
      makeStep("step.setup", "setup", 31, []),
      makeStep("step.product", "product", 32, ["step.asserted"]),
      makeStep("step.asserted", "asserted", 33, ["step.setup"]),
      makeStep("step.observation", "observation", 34, ["step.asserted"]),
    ]);

    await assert.rejects(async () => {
      await runManifestContract(unsatisfied, {
        "step.setup": () => {
          events.push("step.setup");
        },
        "step.product": () => {
          events.push("step.product");
        },
        "step.asserted": () => {
          events.push("step.asserted");
        },
        "step.observation": () => {
          events.push("step.observation");
        },
      }, { reviewer });
    });
    assert.deepEqual(events, ["step.setup"]);
    assert.equal(currentContractCallProvenance(), null);
  });

  await t.test("stops after a thrown handler and restores provenance", async () => {
    const events: string[] = [];

    await assert.rejects(async () => {
      await runManifestContract(manifest, {
        "step.setup": () => {
          events.push("step.setup");
        },
        "step.product": () => {
          events.push("step.product");
          assert.deepEqual(currentContractCallProvenance(), {
            contractId,
            stepId: "step.product",
            obligationId: `${contractId}:step.product`,
            reviewer,
          });
          throw new Error("step.product failed");
        },
        "step.asserted": () => {
          events.push("step.asserted");
        },
        "step.observation": () => {
          events.push("step.observation");
        },
      }, { reviewer });
    }, /step\.product failed/);

    assert.deepEqual(events, ["step.setup", "step.product"]);
    assert.equal(currentContractCallProvenance(), null);
  });
});
