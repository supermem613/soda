import { test } from "node:test";
import assert from "node:assert/strict";
import { commandSpecs } from "../../src/registry.js";

test("tdiff is registered as a synchronous terminal review command", () => {
  const spec = commandSpecs.find((command) => command.path.join(" ") === "tdiff");
  assert.ok(spec);
  assert.deepEqual(spec.input.flags.map((flag) => flag.name), [
    "-c",
    "-m",
    "-s",
    "-p",
    "-i",
  ]);
});
