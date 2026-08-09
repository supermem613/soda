import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { runGitManifestContract } from "./harness.js";
import { basicStagedDiffContract, stagedDiffNamesHandlers } from "./basic-contract-cards.js";

describe("git contract cards", () => {
  it("runs a staged-index diff-names card", { concurrency: true }, async () => {
    const result = await runGitManifestContract(basicStagedDiffContract, stagedDiffNamesHandlers);
    assert.equal(result.commands.length, 1, "the staged-diff card should run the diff verification command");
    const [diffCommand] = result.commands;
    assert.equal(diffCommand.status, 0, "the staged-diff card should inspect the cached diff");
    const names = diffCommand.stdout.split("\0").filter((p) => p.length > 0);
    assert.deepEqual(names, ["staged.txt"], "the card should surface only the staged index path");
  });
});
