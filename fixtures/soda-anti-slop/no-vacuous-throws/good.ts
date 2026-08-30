import { strict as assert } from "node:assert";

assert.throws(() => {
  throw new Error("named");
}, /named/);
