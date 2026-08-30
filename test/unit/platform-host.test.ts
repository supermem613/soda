import test from "node:test";
import assert from "node:assert/strict";
import { ExitSignal, makeCaptureHost } from "../../src/platform/host.js";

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
