import { strict as assert } from "node:assert";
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

const m04Manifest = /* SAFETY: asserted as Manifest. */ JSON.parse(
  readFileSync(new URL("../contracts/dsl/manifests/m04-basic-c.manifest.json", import.meta.url), "utf8"),
) as Manifest;

it("diff-noindex manifest preserves per-case execution order", () => {
  const contract = m04Manifest.contracts.find(({ id }) => id === "diff-noindex-parity");
  assert.ok(contract, "diff-noindex-parity contract should be present");

  const productSteps = contract.steps.filter(
    ({ id, category }) => category === "product" && id.endsWith("-product"),
  );
  const caseBases = productSteps.map(({ id }) => id.slice(0, -"-product".length));
  assert.equal(caseBases.length, 28, "diff-noindex manifest must preserve per-case execution order");
  assert.equal(
    new Set(caseBases).size,
    28,
    "diff-noindex manifest must preserve per-case execution order",
  );
  assert.equal(
    contract.steps.length,
    112,
    "diff-noindex manifest must preserve per-case execution order",
  );

  const sharedFixtureSteps = contract.steps
    .filter(({ id }) => id === "diff-noindex-flat-fixtures" || id === "diff-noindex-directory-fixtures")
    .map(({ id }) => id);
  assert.deepEqual(
    sharedFixtureSteps,
    [],
    "diff-noindex manifest must preserve per-case execution order",
  );

  const actual = contract.steps.map(({ id, category, dependsOn }) => [
    id,
    category,
    dependsOn,
  ]);
  const expected = caseBases.flatMap((base) => [
    [`${base}-setup`, "setup", []],
    [`${base}-git`, "asserted", [`${base}-setup`]],
    [`${base}-product`, "product", [`${base}-git`]],
    [`${base}-observation`, "observation", [`${base}-product`]],
  ]);

  assert.deepEqual(
    actual,
    expected,
    "diff-noindex manifest must preserve per-case execution order",
  );
});
