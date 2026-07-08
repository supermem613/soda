import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { runCli } from "../../src/cli/runCli.js";
import { makeCaptureHost } from "../../src/platform/host.js";

test("route parse error returns a JSON error envelope via the host and a nonzero code", async () => {
  const cap = makeCaptureHost({ homeDir: fs.mkdtempSync(path.join(os.tmpdir(), "sd-route-")) });
  const code = await runCli(["status", "--totally-unknown-flag"], cap.host);
  assert.notEqual(code, 0);
  assert.match(cap.stdout(), /"ok":false/);
});

test("routed command help prints to stderr", async () => {
  const cap = makeCaptureHost({ homeDir: fs.mkdtempSync(path.join(os.tmpdir(), "sd-route-")) });
  const code = await runCli(["status", "--help"], cap.host);
  assert.equal(code, 0);
  assert.equal(cap.stdout(), "");
  assert.match(cap.stderr(), /Usage: sd status/);
});

test("sidequest help lists the sparse-worktree flag", async () => {
  const cap = makeCaptureHost({ homeDir: fs.mkdtempSync(path.join(os.tmpdir(), "sd-route-")) });
  const code = await runCli(["sidequest", "start", "my-sidequest", "--sparse", "src/a.ts", "src/b.ts", "--help"], cap.host);
  assert.equal(code, 0);
  assert.equal(cap.stdout(), "");
  assert.match(cap.stderr(), /--sparse <paths\.\.\.>/);
});
