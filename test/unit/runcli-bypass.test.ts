import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";

import { runCli } from "../../src/cli/runCli.js";
import { makeCaptureHost } from "../../src/platform/host.js";

const mk = () => makeCaptureHost({ homeDir: fs.mkdtempSync(path.join(os.tmpdir(), "sd-bypass-")) });

test("schema --summary output is captured by the host", async () => {
  const cap = mk();
  const code = await runCli(["schema", "--summary"], cap.host);
  assert.equal(code, 0);
  assert.ok(cap.stdout().length > 0);
  JSON.parse(cap.stdout());
});

test("journal missing export output routes a JSON error envelope through the host", async () => {
  const cap = mk();
  const code = await runCli(["journal", "export"], cap.host);
  assert.notEqual(code, 0);
  assert.match(cap.stdout(), /"ok":false/);
});

test("help output is captured by the host", async () => {
  const cap = mk();
  await runCli(["help"], cap.host);
  assert.equal(cap.stdout(), "");
  assert.ok(cap.stderr().length > 0);
});
