import { readFileSync } from "node:fs";
import { test } from "node:test";
import assert from "node:assert/strict";
import { commandSpecs } from "../../src/registry.js";

test("tdiff is registered as a synchronous terminal review command", () => {
  const spec = commandSpecs.find((command) => command.path.join(" ") === "tdiff");
  assert.ok(spec);
  assert.deepEqual(spec.input.flags.map((flag) => flag.name), [
    "-c",
    "-m",
    "--stream",
    "--from-diff",
    "--stdin",
  ]);

  const route = readFileSync("src/cli-routes/artifacts.ts", "utf8");
  assert.match(route, /\.command\("tdiff \[target\]"\)/);
  assert.match(route, /import\("\.\.\/commands\/tdiff\.js"\)/);

  const packageJson = JSON.parse(readFileSync("package.json", "utf8")) as { version: string };
  assert.equal(packageJson.version, "0.42.0");
  const docs = readFileSync("docs/REVIEW-CORE.md", "utf8");
  assert.match(docs, /`sd tdiff` is the synchronous terminal review\s+surface/);
  assert.match(docs, /parity-now/);
  assert.match(docs, /acceptable-degradation/);
  assert.match(docs, /browser-only/);
});
