import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { describe, it } from "node:test";
import { getRepositoryRoot } from "../support/repoRoot.js";

const repositoryRoot = getRepositoryRoot();
const testBackendPath = join(repositoryRoot, "test", "support", "testBackend.ts");
const runnerPath = join(repositoryRoot, "test", "run.mjs");
const tsxLoaderPath = join(repositoryRoot, "node_modules", "tsx", "dist", "loader.mjs");

describe("nested source-runner TypeScript load path", () => {
  // Guards the historic CI failure on Node 22 Windows where nested source
  // runners imported test/support/testBackend.ts through Node strip-only mode
  // and crashed on TypeScript parameter properties
  // (ERR_UNSUPPORTED_TYPESCRIPT_SYNTAX).
  it("keeps testBackend constructor params erasable for strip-only", () => {
    const source = readFileSync(testBackendPath, "utf8");
    assert.doesNotMatch(
      source,
      /constructor\s*\(\s*(?:private|public|protected|readonly)\b/,
      "RecordingGitBackend must stay erasable under Node strip-only",
    );
  });

  it("pins the runner worker tsx loader to an absolute file URL on execArgv", () => {
    const runnerSource = readFileSync(runnerPath, "utf8");
    assert.match(runnerSource, /function resolveTsxLoaderUrl\s*\(/);
    assert.match(
      runnerSource,
      /join\(cursor, ["']node_modules["'], ["']tsx["'], ["']dist["'], ["']loader\.mjs["']\)/,
    );
    assert.match(runnerSource, /execArgv:\s*workerExecArgv/);
    assert.match(runnerSource, /"--import",\s*resolveTsxLoaderUrl\(\)/);
    assert.doesNotMatch(
      runnerSource,
      /NODE_OPTIONS:[\s\S]{0,220}resolveTsxLoaderUrl/,
      "worker must not depend on NODE_OPTIONS for the tsx loader",
    );

    assert.equal(existsSync(tsxLoaderPath), true, `missing tsx loader at ${tsxLoaderPath}`);
    assert.match(pathToFileURL(tsxLoaderPath).href, /^file:/);
  });
});
