import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";

import { runCli } from "../../src/cli/runCli.js";
import { makeCaptureHost } from "../../src/platform/host.js";

test("bare prints usage to stderr, returns 1, process survives", async () => {
  const home = fs.mkdtempSync(path.join(os.tmpdir(), "sd-runcli-"));
  const cap = makeCaptureHost({ homeDir: home });

  const code = await runCli([], cap.host);

  assert.equal(code, 1);
  assert.equal(cap.stdout(), "");
  assert.match(cap.stderr(), /sd v/);
});

test("help prints usage to stderr and returns 0", async () => {
  const home = fs.mkdtempSync(path.join(os.tmpdir(), "sd-runcli-"));
  const cap = makeCaptureHost({ homeDir: home });

  const code = await runCli(["help"], cap.host);

  assert.equal(code, 0);
  assert.equal(cap.stdout(), "");
  assert.match(cap.stderr(), /Usage:/);
});

test("unknown command returns JSON error envelope and nonzero", async () => {
  const home = fs.mkdtempSync(path.join(os.tmpdir(), "sd-runcli-"));
  const cap = makeCaptureHost({ homeDir: home });

  const code = await runCli(["zzz-not-a-command"], cap.host);

  assert.notEqual(code, 0);
  assert.match(cap.stdout(), /"ok":false/);
});
