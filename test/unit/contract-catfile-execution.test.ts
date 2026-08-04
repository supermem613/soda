import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const manifestPath = path.resolve(
  path.dirname(fileURLToPath(import.meta.url)),
  "../contracts/dsl/manifests/m04-basic-c.manifest.json",
);
const manifest = JSON.parse(fs.readFileSync(manifestPath, "utf8"));

describe("contract manifest execution order", () => {
  it("catfile manifest matches execution order", () => {
    const contract = manifest.contracts.find(
      (candidate: { id: string }) => candidate.id === "catfile-batch-large-blob",
    );
    assert.ok(contract, "catfile-batch-large-blob contract must exist");

    const actual = contract.steps.map(
      (step: { id: string; category: string; dependsOn: string[] }) => ({
        id: step.id,
        category: step.category,
        dependsOn: step.dependsOn,
      }),
    );
    const expected = [
      {
        id: "catfile-large-harness-init",
        category: "asserted",
        dependsOn: [],
      },
      {
        id: "catfile-large-write-blob",
        category: "setup",
        dependsOn: ["catfile-large-harness-init"],
      },
      {
        id: "catfile-large-config-user-name",
        category: "asserted",
        dependsOn: ["catfile-large-write-blob"],
      },
      {
        id: "catfile-large-config-user-email",
        category: "asserted",
        dependsOn: ["catfile-large-config-user-name"],
      },
      {
        id: "catfile-large-stage-blob",
        category: "asserted",
        dependsOn: ["catfile-large-config-user-email"],
      },
      {
        id: "catfile-large-commit-blob",
        category: "asserted",
        dependsOn: ["catfile-large-stage-blob"],
      },
      {
        id: "catfile-large-resolve-head",
        category: "observation",
        dependsOn: ["catfile-large-commit-blob"],
      },
      {
        id: "catfile-large-read-batch",
        category: "product",
        dependsOn: ["catfile-large-resolve-head"],
      },
      {
        id: "catfile-large-output-assertions",
        category: "observation",
        dependsOn: ["catfile-large-read-batch"],
      },
    ];

    assert.deepEqual(actual, expected, "catfile manifest must match execution order");
  });
});
