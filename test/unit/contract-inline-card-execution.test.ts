import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";

type Manifest = {
  contracts: Array<{
    id: string;
    steps: Array<{
      category: string;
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

test("inline card manifests match execution categories", () => {
  const cases = [
    {
      contract: m04Manifest.contracts.find(({ id }) => id === "catfile-batch-large-blob"),
      expected: [
        "asserted",
        "setup",
        "asserted",
        "asserted",
        "asserted",
        "asserted",
        "observation",
        "product",
        "observation",
      ],
      id: "catfile-batch-large-blob",
    },
    {
      contract: m04Manifest.contracts.find(({ id }) => id === "hash-object-batch-nonblocking"),
      expected: ["asserted", "setup", "product", "product", "product", "observation"],
      id: "hash-object-batch-nonblocking",
    },
    {
      contract: m08Manifest.contracts.find(({ id }) => id === "merge-commits-large-blob"),
      expected: [
        "asserted",
        "asserted",
        "asserted",
        "setup",
        "asserted",
        "asserted",
        "asserted",
        "setup",
        "setup",
        "asserted",
        "asserted",
        "asserted",
        "setup",
        "product",
        "observation",
        "observation",
        "observation",
      ],
      id: "merge-commits-large-blob",
    },
  ];

  for (const { contract, expected, id } of cases) {
    assert.ok(contract, `${id} contract should be present`);
    assert.deepEqual(
      contract.steps.map(({ category }) => category),
      expected,
      `inline card manifests must match execution categories: ${id}`,
    );
  }
});
