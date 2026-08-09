import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { runGitManifestContract } from "./harness.js";
import { basicMinimalContract, minimalCommitHandlers } from "./basic-contract-cards.js";

describe("git contract cards", () => {
  it("runs a minimal card on the runner-selected production backend", { concurrency: true }, async () => {
    const result = await runGitManifestContract(basicMinimalContract, minimalCommitHandlers);
    assert.ok(result.commands.length >= 2, "the card should run at least the card commands");
    assert.equal(result.commands.at(-1)?.status, 0, "the card should complete the commit command");
    assert.ok(result.metadata.gitVersion, "contract cards should capture a git version");
  });
});
