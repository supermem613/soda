import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { runGitManifestContract } from "./harness.js";
import { basicSideEffectContract, basicSideEffectHandlers } from "./basic-contract-cards.js";

describe("git contract cards", () => {
  it("runs a side-effect card and compares committed command output", { concurrency: true }, async () => {
    const result = await runGitManifestContract(basicSideEffectContract, basicSideEffectHandlers);
    assert.equal(result.commands.length, 6, "the card should run the full card command sequence");
    const [initCommand, addCommand, commitCommand, revParseCommand, lsTreeCommand, showCommand] = result.commands;

    assert.equal(initCommand.status, 0, "the card should initialize the repo");
    assert.equal(addCommand.status, 0, "the card should stage the file");
    assert.equal(commitCommand.status, 0, "the card should commit the file");
    assert.equal(revParseCommand.status, 0, "the card should resolve HEAD");
    assert.equal(lsTreeCommand.status, 0, "the card should inspect the committed tree");
    assert.equal(showCommand.status, 0, "the card should show the blob content");

    assert.ok(revParseCommand.stdout.trim().length > 0, "the card should return a commit SHA from rev-parse");
    assert.ok(lsTreeCommand.stdout.includes("hello.txt"), "the card should list hello.txt in the tree");
    assert.equal(showCommand.stdout, "hello\n", "the card should show the committed blob content");
  });
});
