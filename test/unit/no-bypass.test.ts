import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const srcDir = fileURLToPath(new URL("../../src", import.meta.url));
const repoRoot = fileURLToPath(new URL("../..", import.meta.url));

function walkTsFiles(dir: string): string[] {
  const results: string[] = [];
  const entries = readdirSync(dir, { withFileTypes: true });

  for (const entry of entries) {
    const fullPath = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      results.push(...walkTsFiles(fullPath));
    } else if (entry.isFile() && entry.name.endsWith(".ts")) {
      results.push(fullPath);
    }
  }

  return results;
}

describe("child_process import guard", () => {
  it("allows child_process imports only in src/platform/proc.ts", () => {
    const tsFiles = walkTsFiles(srcDir);
    const importers = tsFiles
      .filter((file) => /child_process/.test(readFileSync(file, "utf8")))
      .map((file) => path.relative(repoRoot, file).split(path.sep).join("/"));
    const sorted = [...importers].sort();

    assert.ok(sorted.includes("src/platform/proc.ts"), "src/platform/proc.ts should import child_process");
    assert.deepEqual(sorted, ["src/platform/proc.ts"]);
  });
});
