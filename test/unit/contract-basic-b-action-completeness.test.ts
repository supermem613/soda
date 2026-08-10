import { strict as assert } from "node:assert";
import { describe, it } from "node:test";
import type { ContractManifestContract } from "../contracts/dsl/manifest.js";

describe("test/unit/contract-basic-b-action-completeness.test.ts", () => {
  it("relocated contracts keep frozen step tuples", async () => {
    const cards = await import("../contracts/git/basic-contract-cards.js");
    const byId: Record<string, ContractManifestContract> = {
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
    const ids: string[] = ["basic-minimal", "basic-side-effect", "basic-staged-diff", "basic-phantom"];
    for (const id of ids) {
      const contract = byId[id];
      assert.ok(contract, id + " missing");
      for (const step of contract.steps) {
        assert.equal(typeof step.id, "string");
        assert.equal(typeof step.category, "string");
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
