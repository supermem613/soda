// AUDIT KEEP_REAL_GIT: after uninit, real git must no longer carry soda guards
import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { runGitManifestContract } from "./harness.js";
import {
  uninitContract,
  uninitHandlers,
} from "./interlock-contract-cards.js";

describe("git interlock contracts", () => {
  it("runs a raw user git commit after uninit card against the runner-selected production backend", async () => {
    const result = await runGitManifestContract(uninitContract, uninitHandlers);
    assert.equal(result.commands.length, 2, "the raw-user-git-after-uninit contract should run blocked and unblocked commit commands");
    assert.equal(result.commands[0].status, 1, "the raw commit before uninit should be blocked");
    assert.equal(result.commands[1].status, 0, "the raw commit after uninit should succeed");
  });
});
