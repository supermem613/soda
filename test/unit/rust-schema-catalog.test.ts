import { strict as assert } from "node:assert";
import { readFileSync } from "node:fs";
import { describe, it } from "node:test";
import { buildSchema } from "../../src/registry.js";

describe("Rust schema catalog", () => {
  it("matches the TypeScript command registry", () => {
    const { cliVersion, ...schema } = buildSchema("generated");
    void cliVersion;
    const expected = JSON.parse(JSON.stringify(schema));
    const actual = JSON.parse(
      readFileSync(new URL("../../rust/src/schema_catalog.json", import.meta.url), "utf8"),
    );

    assert.deepEqual(actual, expected);
  });
});
