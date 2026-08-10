// AUDIT KEEP_REAL_GIT: real guard hooks block raw commit, allow trusted, delegate prior hook
import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { runGitManifestContract } from "./harness.js";
import {
  coexistencePriorHookContract,
  coexistencePriorHookHandlers,
} from "./interlock-contract-cards.js";

describe("git interlock contracts", () => {
  it("runs a coexistence prior-hook card against the runner-selected production backend", async () => {
    const result = await runGitManifestContract(
      coexistencePriorHookContract,
      coexistencePriorHookHandlers,
    );
    assert.equal(result.commands.length, 2, "the coexistence card should run the blocked and trusted commit commands");
    assert.equal(result.commands[0].status, 1, "the coexistence card should observe the blocked raw user commit");
    assert.equal(result.commands[1].status, 0, "the coexistence card should allow the trusted commit to proceed");
  });
});
