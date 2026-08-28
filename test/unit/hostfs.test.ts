import { test } from "node:test";
import assert from "node:assert/strict";
import nodeFs from "node:fs";
import { fs, setHostFs, getHostFs } from "../../src/platform/hostFs.js";
import { isRuntimeFunction } from "../../src/domain/runtime-type.js";

test("default routes to real node:fs", () => {
  assert.equal(getHostFs(), nodeFs);
  assert.equal(fs.existsSync(process.cwd()), nodeFs.existsSync(process.cwd()));
});

test("setHostFs swaps backend and null restores", () => {
  let called = false;
  const fake = new Proxy(nodeFs, {
    get(target, prop) {
      if (prop === "existsSync") {
        return () => {
          called = true;
          return true;
        };
      }
      const value = target[/* SAFETY: asserted as keyof typeof target. */ prop as keyof typeof target];
      return isRuntimeFunction(value) ? Function.prototype.bind.call(value, target) : value;
    },
  });
  setHostFs(fake);
  assert.equal(fs.existsSync("anything"), true);
  assert.equal(called, true);
  setHostFs(null);
  assert.equal(getHostFs(), nodeFs);
});
