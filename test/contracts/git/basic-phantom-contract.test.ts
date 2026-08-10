// AUDIT KEEP_REAL_GIT: PAL phantom-status card against real autocrlf status split
import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { runGitManifestContract } from "./harness.js";
import { basicPhantomContract, phantomStatusHandlers } from "./basic-contract-cards.js";

describe("git contract cards", () => {
  it("runs a phantom-status card", { concurrency: true }, async () => {
    const result = await runGitManifestContract(basicPhantomContract, phantomStatusHandlers);
    assert.equal(result.commands.length, 1, "the phantom-status card should run the status verification command");
    const [statusCommand] = result.commands;
    assert.equal(statusCommand.status, 0, "the phantom-status card should inspect git status");
    assert.ok(statusCommand.stdout.includes("phantom.txt"), "the phantom-status card should report the phantom path in status output");
  });
});
