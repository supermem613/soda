import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

function findRepoRoot(start: string): string {
  let current = start;
  for (;;) {
    if (
      fs.existsSync(path.join(current, ".git")) &&
      fs.existsSync(path.join(current, "scripts", "bundle.mjs"))
    ) {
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

test("the production bundle keeps @supermem613/grits external", () => {
  const buildScript = fs.readFileSync(path.join(root, "scripts", "bundle.mjs"), "utf8");

  assert.match(
    buildScript,
    /external:\s*\[[^\]]*"@supermem613\/grits"[^\]]*\]/,
  );
});
