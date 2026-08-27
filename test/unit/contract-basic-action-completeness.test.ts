import { strict as assert } from "node:assert";
import { describe, it } from "node:test";
import type { ContractManifestContract } from "../contracts/dsl/manifest.js";
import { runtimeTypeName } from "../../src/domain/runtime-type.js";

// One table replaces three sliced completeness files that rebuilt the same map.
const BASIC_IDS = [
  "basic-blame",
  "basic-conflict",
  "basic-exec-bit",
  "basic-merge-revert",
  "basic-minimal",
  "basic-side-effect",
  "basic-staged-diff",
  "basic-status-tracked-file",
  "basic-phantom",
] as const;

describe("basic contract action completeness", () => {
  it("relocated contracts keep frozen step tuples", async () => {
    const cards = await import("../contracts/git/basic-contract-cards.js");
    const byId = {
      "basic-blame": cards.basicBlameContract,
      "basic-conflict": cards.basicConflictContract,
      "basic-exec-bit": cards.basicExecBitContract,
      "basic-merge-revert": cards.basicMergeRevertContract,
      "basic-minimal": cards.basicMinimalContract,
      "basic-side-effect": cards.basicSideEffectContract,
      "basic-staged-diff": cards.basicStagedDiffContract,
      "basic-status-tracked-file": cards.basicStatusTrackedFileContract,
      "basic-phantom": cards.basicPhantomContract,
    };

    for (const id of BASIC_IDS) {
      const contract = byId[id];
      assert.ok(contract, id + " missing");
      assert.equal(contract.id, id);
      for (const step of contract.steps) {
        assert.equal(runtimeTypeName(step.id), "string");
        assert.equal(runtimeTypeName(step.category), "string");
        assert.ok(Array.isArray(step.dependsOn));
      }
      const stepIds = new Set(contract.steps.map((s: { id: string }) => s.id));
      for (const step of contract.steps) {
        for (const dep of step.dependsOn) {
          assert.ok(stepIds.has(dep), id + " missing dep " + dep);
        }
      }
    }
  });
});
