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

describe("git semantic coverage metadata", () => {
  it("requires explicit contract-card or smoke-exemption coverage metadata for mapped git semantics", () => {
    const migrationText = readFileSync(new URL("../interop-migration-map.json", import.meta.url), "utf8");
    const migrationMap = JSON.parse(migrationText) as {
      entries: Array<{
        file: string;
        classification: string;
        coverage?: {
          kind?: string;
          card?: string;
          reason?: string;
        };
      }>;
    };

    for (const entry of migrationMap.entries) {
      assert.ok(entry.coverage, `missing coverage metadata for ${entry.file}`);
      assert.ok(
        typeof entry.coverage?.kind === "string" && entry.coverage.kind.trim().length > 0,
        `coverage.kind missing for ${entry.file}`,
      );
      assert.ok(
        entry.coverage.kind === "contract-card" || entry.coverage.kind === "smoke-exemption",
        `unsupported coverage kind ${entry.coverage.kind} for ${entry.file}`,
      );

      if (entry.coverage.kind === "contract-card") {
        assert.ok(
          typeof entry.coverage.card === "string" && entry.coverage.card.trim().length > 0,
          `contract-card coverage missing card for ${entry.file}`,
        );
      } else {
        assert.ok(
          typeof entry.coverage.reason === "string" && entry.coverage.reason.trim().length > 0,
          `smoke-exemption coverage missing reason for ${entry.file}`,
        );
      }

      if (entry.classification === "smoke-ring") {
        assert.equal(entry.coverage.kind, "smoke-exemption", `smoke-ring entry should use smoke-exemption coverage for ${entry.file}`);
      }

      if (entry.classification === "contract-card") {
        assert.equal(entry.coverage.kind, "contract-card", `contract-card entry should use contract-card coverage for ${entry.file}`);
      }

      if (entry.classification === "memory-scenario") {
        assert.equal(entry.coverage.kind, "contract-card", `memory-scenario entry should use contract-card coverage for ${entry.file}`);
        assert.ok(
          typeof entry.coverage.card === "string" && entry.coverage.card.trim().length > 0,
          `memory-scenario contract-card coverage missing card for ${entry.file}`,
        );
      }
    }
  });
});
