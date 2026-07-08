import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { runGitCard } from "./harness.js";
import { rawUserGitCommitUnblockedAfterUninitCard } from "./interlock-contract-cards.js";

describe("git interlock contracts", () => {
  it("runs a raw user git commit after uninit card against the runner-selected production backend", async () => {
    const result = await runGitCard(rawUserGitCommitUnblockedAfterUninitCard);
    assert.equal(result.commands.length, 1, "the raw-user-git-after-uninit card should run the unblocked commit command");
    assert.equal(result.commands[0].status, 0, "the raw commit after uninit should succeed");
  });
});
