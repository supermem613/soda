import assert from "node:assert/strict";
import { existsSync, readdirSync, readFileSync } from "node:fs";
import path from "node:path";
import { describe, it } from "node:test";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../..", import.meta.url));
const testRoot = path.join(root, "test");

const SUPPORTED_TOP_LEVEL_DIRS = ["component", "contracts", "fixtures", "golden", "support", "unit"];
const TEST_DIRS = new Set(["component", "contracts", "golden", "unit"]);
const CONTRACT_FORBIDDEN_IMPORTS = [
  /from\s+["'](?:\.\.?\/)*support\/testRepo\.js["']/,
  /from\s+["'](?:\.\.?\/)*component\/harness\.js["']/,
];
const COMPONENT_HARNESS_IMPORT = /from\s+["'](?:\.\.?\/)*component\/harness\.js["']/;
const CONTRACT_HARNESS_IMPORT = /from\s+["'](?:\.\.?\/)*contracts\/[^"']*harness\.js["']/;
const CONTRACT_SUPPORT_REPO_IMPORT = /from\s+["'](?:\.\.?\/)*test\/support\/testRepo\.js["']/;
const GOLDEN_HELPER_FORBIDDEN_IMPORTS = [
  { label: "testRepo", pattern: /from\s+["'](?:\.\.?\/)*testRepo\.js["']/ },
  { label: "testBackend", pattern: /from\s+["'](?:\.\.?\/)*testBackend\.js["']/ },
  { label: "component harness", pattern: /from\s+["'](?:\.\.?\/)*component\/harness\.js["']/ },
  { label: "contract harness", pattern: /from\s+["'](?:\.\.?\/)*contracts\/[^"']*harness\.js["']/ },
];
const SUPPORT_HELPER_CONTRACT_HARNESS_IMPORT = /from\s+["'](?:\.\.?\/)*contracts\/[^"']*harness\.js["']/;

function relativeFile(file: string): string {
  return path.relative(root, file).split(path.sep).join("/");
}

function walk(dir: string): string[] {
  const out: string[] = [];
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    if (entry.name === "node_modules" || entry.name === "test-results" || entry.name.startsWith(".runner-")) {
      continue;
    }
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      out.push(...walk(full));
    } else if (entry.isFile()) {
      out.push(full);
    }
  }
  return out;
}

function testSources(): string[] {
  return walk(testRoot)
    .filter((file) => file.endsWith(".test.ts"))
    .map((file) => relativeFile(file))
    .sort();
}

describe("test structure", () => {
  it("keeps the supported test tree taxonomy explicit", () => {
    const directories = readdirSync(testRoot, { withFileTypes: true })
      .filter((entry) => entry.isDirectory())
      .map((entry) => entry.name)
      .sort();

    assert.deepEqual(directories, SUPPORTED_TOP_LEVEL_DIRS);
  });

  it("keeps test files in supported test layers", () => {
    const offenders = testSources().filter((file) => {
      const [, layer] = file.split("/");
      return !TEST_DIRS.has(layer);
    });

    assert.deepEqual(offenders, [], `unsupported test file locations: ${offenders.join(", ")}`);
  });

  it("keeps component and contract harnesses in their owning layers", () => {
    const harnesses = walk(testRoot).map((file) => relativeFile(file));

    assert.ok(harnesses.includes("test/component/harness.ts"), "test/component/harness.ts must exist");
    assert.ok(harnesses.includes("test/contracts/git/harness.ts"), "test/contracts/git/harness.ts must exist");
  });

  it("keeps component harness imports inside component tests", () => {
    const offenders = testSources().filter((file) => {
      const source = readFileSync(path.join(root, file), "utf8");
      return !file.startsWith("test/component/") && COMPONENT_HARNESS_IMPORT.test(source);
    });

    assert.deepEqual(offenders, [], `component harness is only for component tests: ${offenders.join(", ")}`);
  });

  it("keeps contract harness imports inside contract tests", () => {
    const offenders = testSources().filter((file) => {
      const source = readFileSync(path.join(root, file), "utf8");
      return !file.startsWith("test/contracts/") && CONTRACT_HARNESS_IMPORT.test(source);
    });

    assert.deepEqual(offenders, [], `contract harness is only for contract tests: ${offenders.join(", ")}`);
  });

  it("keeps contract tests off the support test repo import edge", () => {
    const offenders = testSources()
      .filter((file) => file.startsWith("test/contracts/"))
      .filter((file) => {
        const source = readFileSync(path.join(root, file), "utf8");
        return CONTRACT_SUPPORT_REPO_IMPORT.test(source);
      });

    assert.deepEqual(offenders, [], `contract tests must not import the support test repo: ${offenders.join(", ")}`);
  });

  it("keeps the golden helper support import edge off test infrastructure", () => {
    const goldenHelpersFile = path.join(root, "test/support/goldenHelpers.ts");

    assert.ok(existsSync(goldenHelpersFile), "test/support/goldenHelpers.ts must exist");

    const source = readFileSync(goldenHelpersFile, "utf8");
    const offenders = GOLDEN_HELPER_FORBIDDEN_IMPORTS.filter(({ pattern }) => pattern.test(source)).map(({ label }) => label);

    assert.deepEqual(offenders, [], `golden helpers must stay off test infrastructure imports: ${offenders.join(", ")}`);
  });

  it("keeps support helpers off contract harness import edges", () => {
    const offenders = walk(path.join(testRoot, "support"))
      .filter((file) => /\.(ts|js|mjs|cts|mts)$/.test(file))
      .filter((file) => {
        const source = readFileSync(file, "utf8");
        return SUPPORT_HELPER_CONTRACT_HARNESS_IMPORT.test(source);
      })
      .map((file) => relativeFile(file))
      .sort();

    assert.deepEqual(offenders, [], `support helpers must not import contract harnesses: ${offenders.join(", ")}`);
  });

  it("keeps contract tests isolated from the MemoryPal test repo and component harness", () => {
    const offenders = testSources()
      .filter((file) => file.startsWith("test/contracts/"))
      .filter((file) => {
        const source = readFileSync(path.join(root, file), "utf8");
        return CONTRACT_FORBIDDEN_IMPORTS.some((pattern) => pattern.test(source));
      });

    assert.deepEqual(offenders, [], `contract tests must stay on the contract harness boundary: ${offenders.join(", ")}`);
  });
});
