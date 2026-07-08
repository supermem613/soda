import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { runGitCard } from "./harness.js";
import { combineOutput, rawUserGitCommitBlockedCard } from "./interlock-contract-cards.js";

describe("git interlock contracts", () => {
  it("runs a raw user git commit card against the runner-selected production backend", async () => {
    const result = await runGitCard(rawUserGitCommitBlockedCard);
    assert.equal(result.commands.length, 1, "the raw-user-git-commit card should run the blocked commit command");
    const [commitCommand] = result.commands;
    assert.equal(commitCommand.status, 1, "the blocked commit should fail");
    const output = combineOutput(commitCommand);
    assert.match(output, /raw git commit blocked/i, "the blocked commit should mention the raw commit interlock");
    assert.match(output, /sd submit/i, "the blocked commit should point users to sd submit");
  });
});
