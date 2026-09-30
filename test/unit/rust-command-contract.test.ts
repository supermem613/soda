import { strict as assert } from "node:assert";
import { describe, it } from "node:test";
import { fileURLToPath } from "node:url";
import { runNodeSync } from "../support/childProcess.js";

describe("Rust command contract catalog", () => {
  it("matches the TypeScript Commander tree", () => {
    const script = new URL("../../scripts/refresh-rust-command-contract.mjs", import.meta.url);
    const result = runNodeSync(
      [fileURLToPath(script), "--check"],
      fileURLToPath(new URL("../..", import.meta.url)),
    );

    assert.equal(result.status, 0, result.stderr);
  });
});
