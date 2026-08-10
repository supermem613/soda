// AUDIT KEEP_REAL_GIT: real pre-push interlock on production git
import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { runGitManifestContract } from "./harness.js";
import {
  combineOutput,
  rawUserGitPushContract,
  rawUserGitPushHandlers,
} from "./interlock-contract-cards.js";

describe("git interlock contracts", () => {
  it("runs a raw user git push card against the runner-selected production backend", async () => {
    const result = await runGitManifestContract(
      rawUserGitPushContract,
      rawUserGitPushHandlers,
    );
    assert.equal(result.commands.length, 1, "the raw-user-git-push card should run the blocked push command");
    const [pushCommand] = result.commands;
    assert.equal(pushCommand.status, 1, "the blocked push should fail");
    const output = combineOutput(pushCommand);
    assert.match(output, /raw git push blocked/i, "the blocked push should mention the raw push interlock");
    assert.match(output, /sd push/i, "the blocked push should point users to sd push");
  });
});
