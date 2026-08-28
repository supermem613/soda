// Component scenarios for the CLI shape itself: argv parsing, help, version.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo } from "./harness.js";

describe("cli / empty argv", () => {
  it("running `sd` bare shows help-like output and exits non-zero", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const out = await r.runSd([]);
      assert.notEqual(out.status, 0, `bare sd exited 0: ${out.stdout}`);
      // Output should mention "Usage:" or list commands, NOT crash.
      assert.match(out.stdout + out.stderr, /usage|commands|help/i);
    } finally {
      r.destroy();
    }
  });
});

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

describe("cli / unknown command", () => {
  it("`sd florp` produces a clear unknown-command error and lists commands or hints", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const out = await r.runSd(["florp"]);
      assert.notEqual(out.status, 0);
      assert.match(out.stderr + out.stdout, /unknown|unrecognized|florp|help/i);
    } finally {
      r.destroy();
    }
  });
});
