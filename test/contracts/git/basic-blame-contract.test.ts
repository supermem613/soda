import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { runGitManifestContract } from "./harness.js";
import { basicBlameContract, blameContentsHandlers } from "./basic-contract-cards.js";

describe("git contract cards", () => {
  it("runs a blame-contents card", { concurrency: true }, async () => {
    const result = await runGitManifestContract(basicBlameContract, blameContentsHandlers);
    assert.equal(result.commands.length, 0, "the blame-contents card should run its verification implicitly inside setup");
  });
});
