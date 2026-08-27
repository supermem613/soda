import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { runtimeTypeName } from "../../src/domain/runtime-type.js";

import { runGlobalCommand } from "../../src/runtime.js";
import { structured } from "../../src/domain/StructuredResult.js";
import { makeCaptureHost, ExitSignal } from "../../src/platform/host.js";
import { SodaError } from "../../src/errors.js";
import { readRecords } from "../../src/journal/log.js";
import { profileJournalDir } from "../../src/config/paths.js";

test("success output routes through host.out", async () => {
  const home = fs.mkdtempSync(path.join(os.tmpdir(), "sd-rt-home-"));
  const cwd = fs.mkdtempSync(path.join(os.tmpdir(), "sd-rt-cwd-"));
  const cap = makeCaptureHost({ homeDir: home });

  await runGlobalCommand("demo", { host: cap.host, workingDir: cwd }, async () => structured("demo", { ok: 1 }));

  assert.match(cap.stdout(), /"command":"demo"/);
  assert.match(cap.stdout(), /"ok":1/);
});

test("SodaError routes error envelope through host.out and exits via host.exit", async () => {
  const home = fs.mkdtempSync(path.join(os.tmpdir(), "sd-rt-home-"));
  const cwd = fs.mkdtempSync(path.join(os.tmpdir(), "sd-rt-cwd-"));
  const cap = makeCaptureHost({ homeDir: home });

  let thrown;
  try {
    await runGlobalCommand("demo", { host: cap.host, workingDir: cwd }, async () => {
      throw new SodaError({ sdMessage: "boom" });
    });
  } catch (e) {
    thrown = e;
  }

  assert.ok(thrown instanceof ExitSignal);
  assert.equal(runtimeTypeName(thrown.code), "number");
  assert.match(cap.stdout(), /"ok":false/);
  assert.match(cap.stdout(), /"error":"boom"/);
});

test("internal errors persist diagnostic details in journal", async () => {
  const home = fs.mkdtempSync(path.join(os.tmpdir(), "sd-rt-home-"));
  const cwd = fs.mkdtempSync(path.join(os.tmpdir(), "sd-rt-cwd-"));
  const cap = makeCaptureHost({ homeDir: home });
  const err = /* SAFETY: asserted as Error & { code?: string }. */ new Error("Unable to update lock within the stale threshold") as Error & { code?: string };
  err.code = "ECOMPROMISED";
  err.stack = [
    "Error: Unable to update lock within the stale threshold",
    "    at C:\\Users\\marcusm\\repos\\soda\\node_modules\\proper-lockfile\\lib\\lockfile.js:136:25",
  ].join("\n");

  try {
    await runGlobalCommand("demo", { host: cap.host, workingDir: cwd }, async () => {
      throw err;
    });
  } catch (e) {
    assert.ok(e instanceof ExitSignal);
    assert.equal(e.code, 2);
  }

  const end = readRecords(profileJournalDir(home)).find((record) => record.type === "end");
  assert.ok(end?.type === "end");
  const error = (/* SAFETY: asserted as typeof end & { error?: { name?: string; code?: string; stack?: string } }. */ end as typeof end & { error?: { name?: string; code?: string; stack?: string } }).error;
  assert.equal(error?.name, "Error");
  assert.equal(error?.code, "ECOMPROMISED");
  assert.match(error?.stack ?? "", /proper-lockfile\\lib\\lockfile\.js:136:25/);
});
