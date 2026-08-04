import { strict as assert } from "node:assert";
import { readFileSync } from "node:fs";
import { it } from "node:test";

const m03Manifest = JSON.parse(
  readFileSync(new URL("../contracts/dsl/manifests/m03-basic-b.manifest.json", import.meta.url), "utf8"),
) as {
  contracts: Array<{
    id: string;
    steps: Array<{
      id: string;
      category: string;
      dependsOn: string[];
    }>;
  }>;
};

it("basic-minimal manifest matches imperative execution order", () => {
  const contract = m03Manifest.contracts.find(({ id }) => id === "basic-minimal");
  assert.ok(contract, "basic-minimal contract should be present");

  const actual = contract.steps.map(({ id, category, dependsOn }) => [
    id,
    category,
    dependsOn,
  ]);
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

  assert.deepEqual(actual, expected, "basic-minimal manifest must match execution order");
});
