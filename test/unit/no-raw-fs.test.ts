import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const srcDir = fileURLToPath(new URL("../../src", import.meta.url));
const repoRoot = fileURLToPath(new URL("../..", import.meta.url));

// Direct `from "node:fs"` imports are confined to these sanctioned modules.
// Every other source file must reach the filesystem through the hostFs seam
// (src/platform/hostFs.ts) so filesystem IO can be swapped for MemoryPal.
const SANCTIONED = new Set([
  // The seam itself owns the single real node:fs import.
  "src/platform/hostFs.ts",
  // Git plumbing that MemGitBackend replaces wholesale: routing it through a
  // memory-bound fs would be circular, so it stays on real node:fs.
  "src/platform/proc.ts",
  "src/git/objectdb.ts",
  "src/git/head.ts",
  "src/git/diff.ts",
  "src/git/mergefile.ts",
  "src/git/ops.ts",
  "src/git/divergence.ts",
]);

// Match only import statements from node:fs (single or double quotes). Inline
// type-only expressions like `import("node:fs").Stats` are erased at compile
// and intentionally NOT matched.
const RAW_FS = /from\s+["']node:fs["']/;

function walkTsFiles(dir: string): string[] {
  const out: string[] = [];
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      out.push(...walkTsFiles(full));
    } else if (entry.isFile() && entry.name.endsWith(".ts")) {
      out.push(full);
    }
  }
  return out;
}

describe("raw node:fs import guard", () => {
  it("direct node:fs imports exist only in sanctioned modules", () => {
    const importers = walkTsFiles(srcDir)
      .filter((file) => RAW_FS.test(readFileSync(file, "utf8")))
      .map((file) => path.relative(repoRoot, file).split(path.sep).join("/"))
      .sort();

    assert.ok(
      importers.includes("src/platform/hostFs.ts"),
      "hostFs.ts owns the real node:fs import; guard must see it",
    );
    for (const file of importers) {
      assert.ok(SANCTIONED.has(file), `raw node:fs import leaked into ${file}; route it through the hostFs seam`);
    }
  });
});
