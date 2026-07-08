import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { runGitCard } from "./harness.js";
import { blameContentsCard } from "./basic-contract-cards.js";

describe("git contract cards", () => {
  it("runs a blame-contents card", { concurrency: true }, async () => {
    const result = await runGitCard(blameContentsCard);
    assert.equal(result.commands.length, 0, "the blame-contents card should run its verification implicitly inside setup");
  });
});
