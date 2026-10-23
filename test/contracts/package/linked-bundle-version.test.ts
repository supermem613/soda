import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { runStaleBundleVersionFixture } from "../../support/localPackageInstall.js";

function findRepoRoot(start: string): string {
  let current = start;
  for (;;) {
    if (fs.existsSync(path.join(current, "package.json")) && fs.existsSync(path.join(current, "scripts", "bundle.mjs"))) {
      return current;
    }
    const parent = path.dirname(current);
    if (parent === current) {
      throw new Error("could not find soda repository root");
    }
    current = parent;
  }
}

const root = findRepoRoot(path.dirname(fileURLToPath(import.meta.url)));

test("a stale linked bundle refuses newer package metadata before running a command", () => {
  const result = runStaleBundleVersionFixture(root);
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /stale Soda bundle/);
  assert.match(result.stderr, new RegExp(result.builtVersion.replaceAll(".", "\\.")));
  assert.match(result.stderr, new RegExp(result.runtimeVersion.replaceAll(".", "\\.")));
});
