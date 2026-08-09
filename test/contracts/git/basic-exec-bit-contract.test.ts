import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { runGitManifestContract } from "./harness.js";
import { basicExecBitContract, execBitHandlers } from "./basic-contract-cards.js";

describe("git contract cards", () => {
  it("runs an exec-bit card", { concurrency: true }, async () => {
    const result = await runGitManifestContract(basicExecBitContract, execBitHandlers);
    assert.equal(result.commands.length, 1, "the exec-bit card should run the verification command");
    const [lsTreeCommand] = result.commands;
    assert.equal(lsTreeCommand.status, 0, "the exec-bit card should inspect the committed tree");
    assert.ok(lsTreeCommand.stdout.includes("run.sh"), "the exec-bit card should list the committed script entry");
  });
});
