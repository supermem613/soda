import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { installAndConvertLocalPackage } from "../../support/localPackageInstall.js";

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

test("a local-folder install builds the current assign conversion", () => {
  const result = installAndConvertLocalPackage(root);
  assert.equal(result.preAssignOwnerCount, 2);
  assert.equal(result.preAssignChunkCount, 1);
  assert.deepEqual(result.openedFiles, [{ path: "f.txt", rev: "head", action: "edit", type: "text" }]);
  assert.deepEqual(result.chunkOwners, ["cl-owner", "cl-owner"]);
  assert.equal(result.pendingVersion, 3);
});
