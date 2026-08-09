import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { it } from "node:test";

type Manifest = {
  contracts: Array<{
    id: string;
    steps: Array<{
      id: string;
      category: string;
      dependsOn: string[];
    }>;
  }>;
};

const m04Manifest = JSON.parse(
  readFileSync(new URL("../contracts/dsl/manifests/m04-basic-c.manifest.json", import.meta.url), "utf8"),
) as Manifest;

it("basic-status manifest includes every imperative action in runtime order", () => {
  const contract = m04Manifest.contracts.find(({ id }) => id === "basic-status-tracked-file");
  assert.ok(contract, "basic-status-tracked-file contract should be present");

  assert.deepEqual(
    contract.steps.map(({ id, category, dependsOn }) => [id, category, dependsOn]),
    [
      ["basic-status-harness-init", "asserted", []],
      ["basic-status-write-baseline", "setup", ["basic-status-harness-init"]],
      ["basic-status-config-user-name", "asserted", ["basic-status-write-baseline"]],
      ["basic-status-config-user-email", "asserted", ["basic-status-config-user-name"]],
      ["basic-status-stage-baseline", "asserted", ["basic-status-config-user-email"]],
      ["basic-status-commit-baseline", "asserted", ["basic-status-stage-baseline"]],
      ["basic-status-write-modified", "setup", ["basic-status-commit-baseline"]],
      ["basic-status-command-observation", "asserted", ["basic-status-write-modified"]],
      ["basic-status-side-effect-observation", "asserted", ["basic-status-command-observation"]],
      ["basic-status-test-assertions", "observation", ["basic-status-side-effect-observation"]],
    ],
    "basic-status manifest must include every imperative action",
  );
});
