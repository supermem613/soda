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

const m04Manifest = /* SAFETY: asserted as Manifest. */ JSON.parse(
  readFileSync(new URL("../contracts/dsl/manifests/m04-basic-c.manifest.json", import.meta.url), "utf8"),
) as Manifest;
const m08Manifest = /* SAFETY: asserted as Manifest. */ JSON.parse(
  readFileSync(
    new URL("../contracts/dsl/manifests/m08-lifecycle-largeblob.manifest.json", import.meta.url),
    "utf8",
  ),
) as Manifest;

test("inline manifests include every imperative action", () => {
  const hashObject = m04Manifest.contracts.find(({ id }) => id === "hash-object-batch-nonblocking");
  assert.ok(hashObject, "hash-object-batch-nonblocking contract should be present");
  assert.deepEqual(
    hashObject.steps.map(({ id, category, dependsOn }) => [id, category, dependsOn]),
    [
      ["hash-object-harness-init", "asserted", []],
      ["hash-object-prepare-blobs", "setup", ["hash-object-harness-init"]],
      ["hash-object-async-race-product", "product", ["hash-object-prepare-blobs"]],
      ["hash-object-async-repeat-product", "product", ["hash-object-async-race-product"]],
      ["hash-object-sync-reference-product", "product", ["hash-object-async-repeat-product"]],
      ["hash-object-output-assertions", "observation", ["hash-object-sync-reference-product"]],
    ],
    "hash-object manifest must include blob preparation",
  );

  const merge = m08Manifest.contracts.find(({ id }) => id === "merge-commits-large-blob");
  assert.ok(merge, "merge-commits-large-blob contract should be present");
  assert.equal(merge.steps.length, 17, "merge-large-blob manifest must include harness initialization");
  assert.deepEqual(
    merge.steps.map(({ id, category, dependsOn }) => [id, category, dependsOn]),
    [
      ["largeblob-harness-init", "asserted", []],
      ["largeblob-config-user-name", "asserted", ["largeblob-harness-init"]],
      ["largeblob-config-user-email", "asserted", ["largeblob-config-user-name"]],
      ["largeblob-seed-file", "setup", ["largeblob-config-user-email"]],
      ["largeblob-git-add-seed", "asserted", ["largeblob-seed-file"]],
      ["largeblob-git-commit-seed", "asserted", ["largeblob-git-add-seed"]],
      ["largeblob-base-head", "asserted", ["largeblob-git-commit-seed"]],
      ["largeblob-size-facet", "setup", ["largeblob-base-head"]],
      ["largeblob-write-blob", "setup", ["largeblob-size-facet"]],
      ["largeblob-git-add-blob", "asserted", ["largeblob-write-blob"]],
      ["largeblob-git-commit-blob", "asserted", ["largeblob-git-add-blob"]],
      ["largeblob-ours-head", "asserted", ["largeblob-git-commit-blob"]],
      ["largeblob-configure-sync-buffer", "setup", ["largeblob-ours-head"]],
      ["largeblob-merge-product", "product", ["largeblob-configure-sync-buffer"]],
      ["largeblob-no-conflicts", "observation", ["largeblob-merge-product"]],
      ["largeblob-merged-tree", "observation", ["largeblob-no-conflicts"]],
      ["largeblob-survives-merge", "observation", ["largeblob-merged-tree"]],
    ],
    "merge-large-blob manifest must include harness initialization",
  );
});
