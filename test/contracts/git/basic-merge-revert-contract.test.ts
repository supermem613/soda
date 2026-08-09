import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { runGitManifestContract } from "./harness.js";
import {
  basicMergeRevertContract,
  mergeCommitRevertHandlers,
} from "./basic-contract-cards.js";

describe("git contract cards", () => {
  it("runs git contract cards for merge-commit revert semantics", { concurrency: true }, async () => {
    const result = await runGitManifestContract(basicMergeRevertContract, mergeCommitRevertHandlers);
    assert.equal(result.commands.length, 0, "the merge-revert card should not require extra verification commands");
  });
});
