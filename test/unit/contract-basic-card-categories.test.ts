import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

type Manifest = {
  contracts: Array<{
    id: string;
    steps: Array<{
      id: string;
      category: string;
    }>;
  }>;
};

const manifestUrls = [
  new URL("../contracts/dsl/manifests/m02-basic-a.manifest.json", import.meta.url),
  new URL("../contracts/dsl/manifests/m03-basic-b.manifest.json", import.meta.url),
];

function loadManifest(url: URL): Manifest {
  return JSON.parse(readFileSync(url, "utf8")) as Manifest;
}

test("pure basic Git card manifests have no product steps", () => {
  const productSteps = manifestUrls.flatMap((url) => {
    const manifest = loadManifest(url);
    return manifest.contracts.flatMap((contract) =>
      contract.steps
        .filter((step) => step.category === "product")
        .map((step) => `${contract.id}/${step.id}`),
    );
  });

  assert.deepEqual(
    productSteps,
    [],
    `pure basic Git card manifests cannot contain product steps: ${productSteps.join(", ")}`,
  );
});
