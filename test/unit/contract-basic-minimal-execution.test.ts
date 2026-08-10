import { strict as assert } from "node:assert";
import { existsSync } from "node:fs";
import path from "node:path";
import { it } from "node:test";

it("basic-minimal stays relocated off the live manifest and keeps frozen step order", async () => {
  assert.equal(
    existsSync(path.resolve(process.cwd(), "test/contracts/git/basic-minimal-contract.test.ts")),
    false,
  );
  const cards = await import("../contracts/git/basic-contract-cards.js");
  const contract = cards.basicMinimalContract;
  assert.equal(contract.id, "basic-minimal");
  const actual = contract.steps.map(({ id, category, dependsOn }) => [id, category, dependsOn]);
  const expected = [
    ["minimal.init", "asserted", []],
    ["minimal.write-hello", "setup", ["minimal.init"]],
    ["minimal.config-user-name", "asserted", ["minimal.write-hello"]],
    ["minimal.config-user-email", "asserted", ["minimal.config-user-name"]],
    ["minimal.add-hello", "asserted", ["minimal.config-user-email"]],
    ["minimal.commit-initial", "asserted", ["minimal.add-hello"]],
    ["minimal.observe-head", "observation", ["minimal.commit-initial"]],
    ["minimal.observe-clean-worktree", "observation", ["minimal.observe-head"]],
    ["minimal.capture-git-version", "asserted", ["minimal.observe-clean-worktree"]],
  ];
  assert.deepEqual(actual, expected);
});
