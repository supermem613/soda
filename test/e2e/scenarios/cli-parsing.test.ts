// E2E scenarios for the CLI shape itself: argv parsing, help, version.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();

describe("cli / empty argv", () => {
  it("running `sd` bare shows help-like output and exits non-zero", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const out = r.runSd([]);
      assert.notEqual(out.status, 0, `bare sd exited 0: ${out.stdout}`);
      // Output should mention "Usage:" or list commands, NOT crash.
      assert.match(out.stdout + out.stderr, /usage|commands|help/i);
    } finally {
      r.destroy();
    }
  });
});

describe("cli / --version", () => {
  it("`sd --version` prints a version and exits 0", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const out = r.runSd(["--version"]);
      assert.equal(out.status, 0, `--version failed: ${out.stderr}`);
      assert.match(out.stdout, /\d+\.\d+/, `version output not version-y: ${out.stdout}`);
    } finally {
      r.destroy();
    }
  });
});

describe("cli / help garbage", () => {
  it("`sd help <unknown>` produces a clear error", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const out = r.runSd(["help", "florpwidget"]);
      // Should not crash. Either help-print or error message.
      assert.notEqual(out.status, 2, `internal error on help garbage: ${out.stderr}`);
    } finally {
      r.destroy();
    }
  });
});

describe("cli / unknown flag", () => {
  it("`sd opened --florp` produces an unknown-flag error", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const out = r.runSd(["opened", "--florp"]);
      assert.notEqual(out.status, 0, `unknown flag accepted silently: ${out.stdout}`);
      assert.match(out.stderr + out.stdout, /unknown|unrecognized|invalid|florp/i,
        `unknown flag error not specific: ${out.stderr}`);
    } finally {
      r.destroy();
    }
  });
});

describe("cli / unknown command", () => {
  it("`sd florp` produces a clear unknown-command error and lists commands or hints", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const out = r.runSd(["florp"]);
      assert.notEqual(out.status, 0);
      assert.match(out.stderr + out.stdout, /unknown|unrecognized|florp|help/i);
    } finally {
      r.destroy();
    }
  });
});

describe("cli / double-dash passthrough", () => {
  it("`sd reopen -c side -- --weird-name.txt` treats --weird-name.txt as a positional", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["--weird-name.txt", "weird\n", "first"]] });
    try {
      // Make the flag-named file a real working-tree change so auto-discovery
      // opens it, then route it into a CL addressing it after `--`.
      r.writeFile("--weird-name.txt", "weird2\n");
      const out = r.runSd(["reopen", "-c", "side", "--", "--weird-name.txt"]);
      // Acceptable outcomes:
      //   (a) success with the file opened in the target CL
      //   (b) failure with a clear error if path resolution treats --weird as
      //       flag-like even after --. Must NOT crash.
      assert.notEqual(out.status, 2,
        `internal error on -- passthrough: ${out.stderr}`);
      if (out.status === 0) {
        const opened = r.runSd(["opened", "-a"]).stdout;
        assert.match(opened, /--weird-name\.txt/);
      }
    } finally {
      r.destroy();
    }
  });
});
