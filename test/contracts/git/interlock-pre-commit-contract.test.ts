import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { runGitCard } from "./harness.js";
import { preCommitHookCard } from "./interlock-contract-cards.js";

describe("git interlock contracts", () => {
  it("runs a pre-commit hook card", async () => {
    const result = await runGitCard(preCommitHookCard);
    assert.equal(result.commands.length, 2, "the hook card should stage and attempt the blocked commit");
    assert.equal(result.commands[0].status, 0, "the hook card should stage the modified file");
    assert.equal(result.commands[1].status, 1, "the hook card should observe the blocked commit");
  });
});
