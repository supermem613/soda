// AUDIT KEEP_REAL_GIT: real core.hooksPath interlock resolution
import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { runGitManifestContract } from "./harness.js";
import {
  userGitHookPathContract,
  userGitHookPathHandlers,
} from "./interlock-contract-cards.js";

describe("git interlock contracts", () => {
  it("runs a user-git hook-path card against the runner-selected production backend", async () => {
    const result = await runGitManifestContract(
      userGitHookPathContract,
      userGitHookPathHandlers,
    );
    assert.equal(result.commands.length, 2, "the hook-path card should run the blocked and trusted commit commands");
    assert.equal(result.commands[0].status, 1, "the hook-path card should observe the blocked user git commit");
    assert.equal(result.commands[1].status, 0, "the hook-path card should allow the trusted commit to proceed");
  });
});
