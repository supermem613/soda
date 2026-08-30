// Component scenarios for the CLI shape itself: argv parsing, help, version.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo } from "./harness.js";

describe("cli / -V", () => {
  it("`sd -V` prints a version and exits 0", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const out = await r.runSd(["-V"]);
      assert.equal(out.status, 0, `-V failed: ${out.stderr}`);
      assert.match(out.stdout, /\d+\.\d+/, `version output not version-y: ${out.stdout}`);
    } finally {
      r.destroy();
    }
  });
});

describe("cli / unknown flag", () => {
  it("`sd opened --florp` produces an unknown-flag error", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const out = await r.runSd(["opened", "--florp"]);
      assert.notEqual(out.status, 0, `unknown flag accepted silently: ${out.stdout}`);
      assert.match(out.stderr + out.stdout, /unknown|unrecognized|invalid|florp/i,
        `unknown flag error not specific: ${out.stderr}`);
    } finally {
      r.destroy();
    }
  });
});

