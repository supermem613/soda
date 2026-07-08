import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { runGitCard } from "./harness.js";
import { statusAndDiffCard } from "./basic-contract-cards.js";

describe("git contract cards", () => {
  it("runs a tracked-file status card", { concurrency: true }, async () => {
    const result = await runGitCard(statusAndDiffCard);
    assert.equal(result.commands.length, 1, "the status card should run the status verification command");
    const [statusCommand] = result.commands;
    assert.equal(statusCommand.status, 0, "the status card should inspect git status");
    assert.ok(statusCommand.stdout.includes("hello.txt"), "the status card should report the modified file in status output");
  });
});
