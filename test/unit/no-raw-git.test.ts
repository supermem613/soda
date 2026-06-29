import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const srcDir = fileURLToPath(new URL("../../src", import.meta.url));
const repoRoot = fileURLToPath(new URL("../..", import.meta.url));

// Raw git argv (git(...) / gitBuf(...)) is confined to these sanctioned modules.
// Every other source file must reach git through the typed pal facade so the
// argv interpreter cannot leak back into commands. The leading boundary excludes
// `.git(` so unrelated regexes do not count as call sites.
const SANCTIONED = new Set([
  "src/git/plumbing.ts",
  "src/git/ops.ts",
  "src/git/refs.ts",
  "src/git/revspec.ts",
  "src/git/divergence.ts",
  "src/merge/mergeCommits.ts",
  "src/merge/threeWayMerge.ts",
  "src/output/clDiff.ts",
]);

const RAW_GIT = /(?<![.\w])git(?:Buf)?\(/;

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

describe("raw git argv guard", () => {
  it("git()/gitBuf() call sites exist only in sanctioned modules", () => {
    const callers = walkTsFiles(srcDir)
      .filter((file) => RAW_GIT.test(readFileSync(file, "utf8")))
      .map((file) => path.relative(repoRoot, file).split(path.sep).join("/"))
      .sort();

    assert.ok(callers.includes("src/git/plumbing.ts"), "plumbing.ts defines the raw git wrappers");
    for (const file of callers) {
      assert.ok(SANCTIONED.has(file), `raw git argv leaked into ${file}; route it through the pal facade`);
    }
  });
});
