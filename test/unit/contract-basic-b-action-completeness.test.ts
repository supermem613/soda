import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";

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

type StepTuple = [string, string, string[]];

const manifest = JSON.parse(
  readFileSync(new URL("../contracts/dsl/manifests/m03-basic-b.manifest.json", import.meta.url), "utf8"),
) as Manifest;

function contract(id: string): Manifest["contracts"][number] {
  const selected = manifest.contracts.find((candidate) => candidate.id === id);
  assert.ok(selected, `${id} contract should be present`);
  return selected;
}

function tuples(id: string): StepTuple[] {
  return contract(id).steps.map(({ id: stepId, category, dependsOn }) => [stepId, category, dependsOn]);
}

test("basic-b manifests include every imperative action in runtime order", () => {
  assert.deepEqual(
    tuples("basic-phantom"),
    [
      ["phantom.init", "asserted", []],
      ["phantom.write-attributes", "setup", ["phantom.init"]],
      ["phantom.write-phantom-baseline", "setup", ["phantom.write-attributes"]],
      ["phantom.write-real-baseline", "setup", ["phantom.write-phantom-baseline"]],
      ["phantom.config-user-name", "asserted", ["phantom.write-real-baseline"]],
      ["phantom.config-user-email", "asserted", ["phantom.config-user-name"]],
      ["phantom.add-baseline", "asserted", ["phantom.config-user-email"]],
      ["phantom.commit-base", "asserted", ["phantom.add-baseline"]],
      ["phantom.write-phantom-crlf", "setup", ["phantom.commit-base"]],
      ["phantom.stage-crlf", "asserted", ["phantom.write-phantom-crlf"]],
      ["phantom.write-phantom-lf", "setup", ["phantom.stage-crlf"]],
      ["phantom.write-real-edit", "setup", ["phantom.write-phantom-lf"]],
      ["phantom.product-status", "asserted", ["phantom.write-real-edit"]],
      ["phantom.observe-status", "asserted", ["phantom.product-status"]],
    ],
    "basic-b manifests must include every imperative action",
  );

  assert.deepEqual(
    tuples("basic-side-effect"),
    [
      ["side-effect.init", "asserted", []],
      ["side-effect.write-hello", "setup", ["side-effect.init"]],
      ["side-effect.config-user-name", "asserted", ["side-effect.write-hello"]],
      ["side-effect.config-user-email", "asserted", ["side-effect.config-user-name"]],
      ["side-effect.product-init", "asserted", ["side-effect.config-user-email"]],
      ["side-effect.product-add", "asserted", ["side-effect.product-init"]],
      ["side-effect.product-commit", "asserted", ["side-effect.product-add"]],
      ["side-effect.product-rev-parse", "asserted", ["side-effect.product-commit"]],
      ["side-effect.product-ls-tree", "asserted", ["side-effect.product-rev-parse"]],
      ["side-effect.product-show", "asserted", ["side-effect.product-ls-tree"]],
      ["side-effect.observe-symbolic-head", "asserted", ["side-effect.product-show"]],
      ["side-effect.observe-head-commit", "asserted", ["side-effect.observe-symbolic-head"]],
      ["side-effect.observe-symbolic-commit", "asserted", ["side-effect.observe-head-commit"]],
      ["side-effect.observe-tree", "asserted", ["side-effect.observe-symbolic-commit"]],
      ["side-effect.observe-blob", "asserted", ["side-effect.observe-tree"]],
      ["side-effect.observe-worktree-bytes", "observation", ["side-effect.observe-blob"]],
    ],
    "basic-b manifests must include every imperative action",
  );

  assert.deepEqual(
    tuples("basic-staged-diff"),
    [
      ["staged.init", "asserted", []],
      ["staged.write-worktree-only-baseline", "setup", ["staged.init"]],
      ["staged.write-staged-baseline", "setup", ["staged.write-worktree-only-baseline"]],
      ["staged.config-user-name", "asserted", ["staged.write-staged-baseline"]],
      ["staged.config-user-email", "asserted", ["staged.config-user-name"]],
      ["staged.add-baseline", "asserted", ["staged.config-user-email"]],
      ["staged.commit-baseline", "asserted", ["staged.add-baseline"]],
      ["staged.write-worktree-only-edit", "setup", ["staged.commit-baseline"]],
      ["staged.write-staged-edit", "setup", ["staged.write-worktree-only-edit"]],
      ["staged.add-index-change", "asserted", ["staged.write-staged-edit"]],
      ["staged.write-untracked", "setup", ["staged.add-index-change"]],
      ["staged.product-diff-names", "asserted", ["staged.write-untracked"]],
      ["staged.observe-diff-names", "asserted", ["staged.product-diff-names"]],
    ],
    "basic-b manifests must include every imperative action",
  );
});
