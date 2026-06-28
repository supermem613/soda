import test from "node:test";
import assert from "node:assert/strict";
import os from "node:os";
import { ExitSignal, makeCaptureHost, productionHost } from "../../src/platform/host.js";

test("capture host accumulates IO and exit signaling", () => {
  const homeDir = "/tmp/host-home";
  const capture = makeCaptureHost({ homeDir });
  const host = capture.host;

  host.out("a");
  host.out("b");
  assert.equal(capture.stdout(), "ab");

  host.err("c");
  host.err("d");
  assert.equal(capture.stderr(), "cd");

  host.setExitCode(3);
  assert.equal(capture.exitCode(), 3);
  assert.equal(host.exitCode(), 3);

  assert.throws(
    () => host.exit(7),
    (err) => {
      assert.ok(err instanceof ExitSignal);
      assert.equal(err.code, 7);
      return true;
    },
  );

  assert.equal(host.homeDir(), homeDir);
});

test("production host uses os.homedir and exposes function-shaped interface", () => {
  assert.equal(productionHost.homeDir(), os.homedir());
  assert.equal(typeof productionHost.out, "function");
  assert.equal(typeof productionHost.err, "function");
  assert.equal(typeof productionHost.setExitCode, "function");
  assert.equal(typeof productionHost.exit, "function");
  assert.equal(typeof productionHost.homeDir, "function");
  assert.equal(typeof productionHost.exitCode, "function");
  assert.equal(typeof productionHost.exitCode(), "number");
});
