import { test } from "node:test";
import assert from "node:assert/strict";
import nodeFs from "node:fs";
import { fs, setHostFs, getHostFs } from "../../src/platform/hostFs.js";

test("default routes to real node:fs", () => {
  assert.equal(getHostFs(), nodeFs);
  assert.equal(fs.existsSync(process.cwd()), nodeFs.existsSync(process.cwd()));
});

test("setHostFs swaps backend and null restores", () => {
  let called = false;
  const fake = /* SAFETY: asserted as typeof nodeFs. */ {
    existsSync: () => {
      called = true;
      return true;
    },
  } as typeof nodeFs;
  setHostFs(fake);
  assert.equal(fs.existsSync("anything"), true);
  assert.equal(called, true);
  setHostFs(null);
  assert.equal(getHostFs(), nodeFs);
});
