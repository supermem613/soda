// Staleness guard for the git->sd coverage matrix.
//
// The git-equivalence mapping is declared on each CommandSpec via the
// `gitEquivalence` manifest in src/registry.ts. `renderGitCoverage()` renders
// that manifest into a fenced region of docs/GIT-COVERAGE.md, written by
// scripts/generate-git-coverage.mjs. This test fails whenever the committed
// fenced region drifts from the manifest, so the mapping table can never be
// hand-edited out of sync with the command catalog.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import * as registry from "../../src/registry.js";
import { runtimeTypeName } from "../../src/domain/runtime-type.js";

const repoRoot = fileURLToPath(new URL("../..", import.meta.url));
const BEGIN = "<!-- BEGIN GENERATED git-coverage -->";
const END = "<!-- END GENERATED git-coverage -->";

function generatedRegion(doc: string): string {
  const start = doc.indexOf(BEGIN);
  const end = doc.indexOf(END);
  assert.notEqual(start, -1, "docs/GIT-COVERAGE.md is missing the generated-region BEGIN marker");
  assert.notEqual(end, -1, "docs/GIT-COVERAGE.md is missing the generated-region END marker");
  assert.ok(end > start, "generated-region END marker precedes BEGIN marker");
  return doc.slice(start, end + END.length);
}

describe("git coverage parity", () => {
  it("exposes a renderGitCoverage() renderer", () => {
    assert.equal(runtimeTypeName(registry.renderGitCoverage), "function", "src/registry.ts must export renderGitCoverage()");
  });

  it("keeps docs/GIT-COVERAGE.md generated region in sync with the manifest", () => {
    const doc = readFileSync(path.join(repoRoot, "docs", "GIT-COVERAGE.md"), "utf8");
    const rendered = registry.renderGitCoverage();
    assert.equal(generatedRegion(doc), rendered, "docs/GIT-COVERAGE.md generated region is stale; run scripts/generate-git-coverage.mjs");
  });

  it("declares the core git->sd rows in the manifest", () => {
    const gitForms = new Set<string>();
    for (const spec of registry.commandSpecs) {
      for (const entry of spec.gitEquivalence ?? []) {
        gitForms.add(entry.git);
      }
    }
    for (const required of ["git status", "git log", "git diff"]) {
      assert.ok(gitForms.has(required), `manifest is missing the ${required} equivalence row`);
    }
  });
});
