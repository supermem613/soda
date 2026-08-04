import fs from "node:fs";
import path from "node:path";
import { strict as assert } from "node:assert";
import { describe, it } from "node:test";
import {
  validateContractManifest,
  type ContractManifest,
} from "../contracts/dsl/manifest.js";

const manifest = validateContractManifest(
  JSON.parse(
    fs.readFileSync(
      path.resolve(
        process.cwd(),
        "test/contracts/dsl/manifests/m02-basic-a.manifest.json",
      ),
      "utf8",
    ),
  ) as ContractManifest,
);

const expectedTuples = {
  "basic-blame": [
    ["blame-init", "asserted", []],
    ["blame-write-baseline", "setup", ["blame-init"]],
    ["blame-config-user-name", "asserted", ["blame-write-baseline"]],
    ["blame-config-user-email", "asserted", ["blame-config-user-name"]],
    ["blame-stage-baseline", "asserted", ["blame-config-user-email"]],
    ["blame-commit-baseline", "asserted", ["blame-stage-baseline"]],
    ["blame-observe-baseline-head", "asserted", ["blame-commit-baseline"]],
    ["blame-write-rendered", "setup", ["blame-observe-baseline-head"]],
    ["blame-rendered-contents", "asserted", ["blame-write-rendered"]],
    ["blame-assert-porcelain-metadata", "observation", ["blame-rendered-contents"]],
  ],
  "basic-conflict": [
    ["conflict-init", "asserted", []],
    ["conflict-write-base", "setup", ["conflict-init"]],
    ["conflict-config-user-name", "asserted", ["conflict-write-base"]],
    ["conflict-config-user-email", "asserted", ["conflict-config-user-name"]],
    ["conflict-stage-base", "asserted", ["conflict-config-user-email"]],
    ["conflict-commit-base", "asserted", ["conflict-stage-base"]],
    ["conflict-write-ours", "setup", ["conflict-commit-base"]],
    ["conflict-write-theirs", "setup", ["conflict-write-ours"]],
    ["conflict-produce-markers", "asserted", ["conflict-write-theirs"]],
    ["conflict-read-merged-file", "observation", ["conflict-produce-markers"]],
    ["conflict-normalize-merged-file", "setup", ["conflict-read-merged-file"]],
    ["conflict-assert-markers", "observation", ["conflict-normalize-merged-file"]],
    ["conflict-remove-ours", "setup", ["conflict-assert-markers"]],
    ["conflict-remove-theirs", "setup", ["conflict-remove-ours"]],
    ["conflict-write-resolution", "setup", ["conflict-remove-theirs"]],
    ["conflict-stage-resolution", "asserted", ["conflict-write-resolution"]],
    ["conflict-commit-resolution", "asserted", ["conflict-stage-resolution"]],
    ["conflict-command-status", "asserted", ["conflict-commit-resolution"]],
    ["conflict-command-show", "asserted", ["conflict-command-status"]],
    ["conflict-observe-clean-status", "asserted", ["conflict-command-show"]],
    ["conflict-observe-resolved-content", "asserted", ["conflict-observe-clean-status"]],
  ],
  "basic-exec-bit": [
    ["exec-init", "asserted", []],
    ["exec-write-script", "setup", ["exec-init"]],
    ["exec-config-user-name", "asserted", ["exec-write-script"]],
    ["exec-config-user-email", "asserted", ["exec-config-user-name"]],
    ["exec-enable-filemode", "asserted", ["exec-config-user-email"]],
    ["exec-stage-script", "asserted", ["exec-enable-filemode"]],
    ["exec-set-index-mode", "asserted", ["exec-stage-script"]],
    ["exec-commit-script", "asserted", ["exec-set-index-mode"]],
    ["exec-command-tree", "asserted", ["exec-commit-script"]],
    ["exec-observe-tree-entry", "asserted", ["exec-command-tree"]],
  ],
  "basic-merge-revert": [
    ["revert-init", "asserted", []],
    ["revert-write-base", "setup", ["revert-init"]],
    ["revert-config-user-name", "asserted", ["revert-write-base"]],
    ["revert-config-user-email", "asserted", ["revert-config-user-name"]],
    ["revert-stage-base", "asserted", ["revert-config-user-email"]],
    ["revert-commit-base", "asserted", ["revert-stage-base"]],
    ["revert-write-feature", "setup", ["revert-commit-base"]],
    ["revert-stage-feature", "asserted", ["revert-write-feature"]],
    ["revert-commit-feature", "asserted", ["revert-stage-feature"]],
    ["revert-create-merge", "asserted", ["revert-commit-feature"]],
    ["revert-reject-merge", "asserted", ["revert-create-merge"]],
    ["revert-observe-head", "asserted", ["revert-reject-merge"]],
    ["revert-observe-clean-status", "asserted", ["revert-observe-head"]],
  ],
} as const;

describe("basic-a manifest completeness", () => {
  it("basic-a manifests include every imperative action in runtime order", () => {
    for (const [contractId, expected] of Object.entries(expectedTuples)) {
      const contract = manifest.contracts.find(({ id }) => id === contractId);
      assert.ok(contract, `manifest contract ${contractId} is required`);
      assert.deepEqual(
        contract.steps.map(({ id, category, dependsOn }) => [id, category, dependsOn]),
        expected,
        "basic-a manifests must include every imperative action",
      );
    }
  });
});
