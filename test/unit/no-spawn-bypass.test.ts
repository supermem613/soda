import { describe, it, before } from "node:test";
import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../..", import.meta.url));

// Tests must not touch subprocess primitives directly. This static guard makes
// imports fail review before they become slow tests.
const PRODUCTION_PROCESS_SEAM = "src/platform/proc.ts";
const GUARD_FILE = "test/unit/no-spawn-bypass.test.ts";

const ALLOW = new Set([
  "test/unit/oxlint-anti-slop.test.ts",
  "test/unit/oxlint-soda-bans.test.ts",
  "test/unit/oxlint-soda-anti-slop.test.ts",
  "test/unit/package-scripts.test.ts",
]);

const FORBIDDEN = [
  /child_process/,
  /node:cluster/,
  /node:worker_threads/,
  /from\s+["']cluster["']/,
  /from\s+["']worker_threads["']/,
  /require\(["']cluster["']\)/,
  /require\(["']worker_threads["']\)/,
  /cross-spawn/,
  /execa/,
  /node-pty/,
];

const BACKEND_SETUP_INFRA = new Set([
  "test/component/harness.ts",
  "test/support/testRepo.ts",
  "test/support/testBackend.ts",
]);

const BACKEND_SETUP_FORBIDDEN = [
  /RealGitBackend/,
  /installRealGitBackend/,
  /setGitBackend/,
  /withTemporaryGitBackend/,
  /withNoGitBackend/,
];

function relativeFile(file: string): string {
  return path.relative(root, file).split(path.sep).join("/");
}

function walk(dir: string): string[] {
  const out: string[] = [];
  for (const e of readdirSync(dir, { withFileTypes: true })) {
    if (e.name === "node_modules" || e.name === "dist" || e.name.startsWith(".runner-")) {
      continue;
    }
    const full = path.join(dir, e.name);
    if (e.isDirectory()) {
      out.push(...walk(full));
    } else if (e.isFile() && /\.(mjs|ts)$/.test(e.name)) {
      out.push(full);
    }
  }
  return out;
}

describe("subprocess bypass guard", () => {
  // One walk + one read of src and test. Both guards share the inventory so the
  // suite does not pay a second full-tree IO pass for the same files.
  let srcFiles: string[] = [];
  let testFiles: string[] = [];
  let textByFile = new Map<string, string>();

  before(() => {
    srcFiles = walk(path.join(root, "src"));
    testFiles = walk(path.join(root, "test"));
    textByFile = new Map();
    for (const file of srcFiles) {
      textByFile.set(file, readFileSync(file, "utf8"));
    }
    for (const file of testFiles) {
      textByFile.set(file, readFileSync(file, "utf8"));
    }
  });

  it("only the production seam and test guards touch process-creation APIs", () => {
    const testCases = testFiles.filter((file) => file.endsWith(".test.ts") && relativeFile(file) !== GUARD_FILE);
    const users = [...srcFiles, ...testCases]
      .filter((f) => {
        const text = textByFile.get(f) ?? "";
        return FORBIDDEN.some((pattern) => pattern.test(text));
      })
      .map((f) => relativeFile(f))
      .sort();

    assert.ok(users.includes(PRODUCTION_PROCESS_SEAM), "proc.ts is the production spawn seam");
    const offenders = users.filter((f) => f !== PRODUCTION_PROCESS_SEAM && !ALLOW.has(f));
    assert.deepEqual(offenders, [], `test process creation is blocked: ${offenders.join(", ")}`);
  });

  it("keeps backend setup ownership centralized in true infrastructure only", () => {
    const owners = testFiles
      .filter((f) => {
        const relativePath = relativeFile(f);
        return relativePath !== GUARD_FILE && BACKEND_SETUP_FORBIDDEN.some((pattern) => pattern.test(textByFile.get(f) ?? ""));
      })
      .map((f) => relativeFile(f))
      .sort();

    const offenders = owners.filter((file) => !BACKEND_SETUP_INFRA.has(file));
    assert.deepEqual(offenders, [], `backend setup ownership must stay in true infrastructure: ${offenders.join(", ")}`);
  });
});
