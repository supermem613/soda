import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { runCli } from "../../src/cli/runCli.js";
import { makeCaptureHost } from "../../src/platform/host.js";

test("route parse error returns a JSON error envelope via the host and a nonzero code", async () => {
  const cap = makeCaptureHost({ homeDir: fs.mkdtempSync(path.join(os.tmpdir(), "sd-route-")) });
  const code = await runCli(["status", "-q"], cap.host);
  assert.notEqual(code, 0);
  assert.equal(cap.stderr(), "");
  const parsed = /* SAFETY: asserted as { ok: boolean; command: string; schema?: string; help?: string; }. */ JSON.parse(cap.stdout()) as { ok: boolean; command: string; schema?: string; help?: string; };
  assert.equal(parsed.ok, false);
  assert.equal(parsed.command, "status");
  const pointer = parsed.schema ?? parsed.help ?? "";
  assert.match(pointer, /schema|help/i);
});

test("routed command help prints to stderr", async () => {
  const cap = makeCaptureHost({ homeDir: fs.mkdtempSync(path.join(os.tmpdir(), "sd-route-")) });
  const code = await runCli(["status", "-h"], cap.host);
  assert.equal(code, 0);
  assert.equal(cap.stdout(), "");
  assert.match(cap.stderr(), /Usage: sd status/);
});

test("sidequest help lists the sparse-worktree flag", async () => {
  const cap = makeCaptureHost({ homeDir: fs.mkdtempSync(path.join(os.tmpdir(), "sd-route-")) });
  const code = await runCli(["sidequest", "start", "my-sidequest", "-z", "src/a.ts", "src/b.ts", "-h"], cap.host);
  assert.equal(code, 0);
  assert.equal(cap.stdout(), "");
  assert.match(cap.stderr(), /-z <paths\.\.\.>/);
});
