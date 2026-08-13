import { readFileSync } from "node:fs";
import path from "node:path";
import { test } from "node:test";
import assert from "node:assert/strict";
import { fileURLToPath } from "node:url";

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..");
const sharedModules = ["records", "normalize", "providers", "fileIndex", "fileNav", "fileTree", "liveSession", "fsWatch", "controller", "source", "capturedInput"];
const forbiddenImports = [
  "../vdiff/html.js",
  "../vdiff/server.js",
  "../vdiff/window.js",
  "../vdiff/profile.js",
  "../vdiff/session.js",
];

test("renderer-neutral review modules live under src/review and keep renderer imports outside", () => {
  for (const moduleName of sharedModules) {
    const modulePath = path.join(repoRoot, "src", "review", `${moduleName}.ts`);
    const source = readFileSync(modulePath, "utf8");
    for (const forbiddenImport of forbiddenImports) {
      assert.equal(
        source.includes(forbiddenImport),
        false,
        `${modulePath} imports renderer or lifecycle module ${forbiddenImport}`,
      );
    }
  }
});
