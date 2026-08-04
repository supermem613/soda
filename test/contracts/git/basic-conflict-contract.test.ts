import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { runGitManifestContract } from "./harness.js";
import {
  basicConflictContract,
  samePathConflictContinueHandlers,
} from "./basic-contract-cards.js";

describe("git contract cards", () => {
  it("runs a same-path conflict card", { concurrency: true }, async () => {
    const result = await runGitManifestContract(
      basicConflictContract,
      samePathConflictContinueHandlers,
    );
    assert.equal(result.commands.length, 2, "the conflict card should run the verification commands");
    const [statusCommand, showCommand] = result.commands;
    assert.equal(statusCommand.status, 0, "the conflict card should report a clean worktree");
    assert.equal(statusCommand.stdout, "", "the conflict card should leave no pending changes");
    assert.equal(showCommand.status, 0, "the conflict card should show the resolved merge result");
    assert.equal(showCommand.stdout, "resolved\n", "the conflict card should preserve the resolved file content");
  });
});
