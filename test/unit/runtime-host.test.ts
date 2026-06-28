import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";

import { runGlobalCommand } from "../../src/runtime.js";
import { structured } from "../../src/domain/StructuredResult.js";
import { makeCaptureHost, ExitSignal } from "../../src/platform/host.js";
import { SodaError } from "../../src/errors.js";

async function successOutputRoutesThroughHostOut() {
  const home = fs.mkdtempSync(path.join(os.tmpdir(), "sd-rt-home-"));
  const cwd = fs.mkdtempSync(path.join(os.tmpdir(), "sd-rt-cwd-"));
  const cap = makeCaptureHost({ homeDir: home });

  await runGlobalCommand("demo", { host: cap.host, workingDir: cwd }, async () => structured("demo", { ok: 1 }));

  assert.match(cap.stdout(), /"command":"demo"/);
  assert.match(cap.stdout(), /"ok":1/);
}

async function sodaErrorRoutesThroughHostOutAndExit() {
  const home2 = fs.mkdtempSync(path.join(os.tmpdir(), "sd-rt-home-"));
  const cwd2 = fs.mkdtempSync(path.join(os.tmpdir(), "sd-rt-cwd-"));
  const cap2 = makeCaptureHost({ homeDir: home2 });

  let thrown;
  try {
    await runGlobalCommand("demo", { host: cap2.host, workingDir: cwd2 }, async () => {
      throw new SodaError({ sdMessage: "boom" });
    });
  } catch (e) {
    thrown = e;
  }

  assert.ok(thrown instanceof ExitSignal);
  assert.equal(typeof thrown.code, "number");
  assert.match(cap2.stdout(), /"ok":false/);
  assert.match(cap2.stdout(), /"error":"boom"/);
}

const cases = [
  ["success output routes through host.out", successOutputRoutesThroughHostOut],
  ["SodaError routes error envelope through host.out and exits via host.exit", sodaErrorRoutesThroughHostOutAndExit],
] as const;

let pass = 0;
let fail = 0;
for (const [name, fn] of cases) {
  try {
    await fn();
    pass += 1;
    console.log(`ok 1 - ${name}`);
  } catch (err) {
    fail += 1;
    console.log(`not ok 1 - ${name}`);
    const message = err instanceof Error ? err.stack ?? err.message : String(err);
    console.log(`  ${message.split("\n")[0]}`);
  }
}

console.log(`# tests ${cases.length}`);
console.log(`# pass ${pass}`);
console.log(`# fail ${fail}`);

if (fail > 0) {
  process.exitCode = 1;
}
