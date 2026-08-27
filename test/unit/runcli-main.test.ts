import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { runtimeTypeName } from "../../src/domain/runtime-type.js";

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

test("sidequest without a subcommand returns a JSON error envelope on stdout and no stderr", async () => {
  const home = fs.mkdtempSync(path.join(os.tmpdir(), "sd-runcli-"));
  const cap = makeCaptureHost({ homeDir: home });

  const code = await runCli(["sidequest"], cap.host);

  assert.notEqual(code, 0);
  assert.equal(cap.stderr(), "");
  const parsed = /* SAFETY: asserted as { ok: boolean; command: string; missingParameter?: string; "missing-parameter"?: string; schema?: string; help?: string; }. */ JSON.parse(cap.stdout()) as { ok: boolean; command: string; missingParameter?: string; "missing-parameter"?: string; schema?: string; help?: string; };
  assert.equal(parsed.ok, false);
  assert.equal(parsed.command, "sidequest");
  const missing = parsed.missingParameter ?? parsed["missing-parameter"];
  assert.equal(runtimeTypeName(missing), "string");
  const pointer = parsed.schema ?? parsed.help ?? "";
  assert.match(pointer, /sd schema sidequest/i);
});
