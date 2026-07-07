import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../..", import.meta.url));

// Tests must not touch subprocess primitives directly. The runner installs a
// runtime guard that blocks child_process calls inside each test process. This
// static guard makes imports fail review before they become slow tests.
const PRODUCTION_PROCESS_SEAM = "src/platform/proc.ts";

const ALLOW = new Set([
  "test/no-subprocess-guard.mjs",
  "test/contracts/sidequest/sidequest-orphan.test.ts",
  "test/interop/repo-bootstrap-production.test.ts",
  "test/unit/no-bypass.test.ts",
  "test/unit/no-spawn-bypass.test.ts",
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

const BACKEND_SETUP_ALLOW = new Set([
  "test/unit/no-spawn-bypass.test.ts",
]);

const BACKEND_SETUP_INFRA = new Set([
  "test/e2e/harness.ts",
  "test/support/testBackend.ts",
]);

const BACKEND_SETUP_FORBIDDEN = [
  /RealGitBackend/,
  /installRealGitBackend/,
  /setGitBackend/,
  /withTemporaryGitBackend/,
  /withNoGitBackend/,
];

function walk(dir: string): string[] {
  const out: string[] = [];
  for (const e of readdirSync(dir, { withFileTypes: true })) {
    if (e.name === "node_modules" || e.name === "dist") {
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

function walkTestFiles(dir: string): string[] {
  return walk(dir).filter((file) => file.endsWith(".test.ts"));
}

function walkBackendSetupGuardFiles(dir: string): string[] {
  return walk(dir).filter((file) =>
    !BACKEND_SETUP_INFRA.has(path.relative(root, file).split(path.sep).join("/")),
  );
}

describe("subprocess bypass guard", () => {
  it("only the production seam and test guards touch process-creation APIs", () => {
    const users = [...walk(path.join(root, "src")), ...walkTestFiles(path.join(root, "test"))]
      .filter((f) => {
        const text = readFileSync(f, "utf8");
        return FORBIDDEN.some((pattern) => pattern.test(text));
      })
      .map((f) => path.relative(root, f).split(path.sep).join("/"))
      .sort();

    assert.ok(users.includes(PRODUCTION_PROCESS_SEAM), "proc.ts is the production spawn seam");
    const offenders = users.filter((f) => f !== PRODUCTION_PROCESS_SEAM && !ALLOW.has(f));
    assert.deepEqual(offenders, [], `test process creation is blocked: ${offenders.join(", ")}`);
  });

  it("keeps backend setup out of ordinary test files", () => {
    const users = walkBackendSetupGuardFiles(path.join(root, "test"))
      .filter((f) => {
        const text = readFileSync(f, "utf8");
        return BACKEND_SETUP_FORBIDDEN.some((pattern) => pattern.test(text));
      })
      .map((f) => path.relative(root, f).split(path.sep).join("/"))
      .sort();

    const offenders = users.filter((f) => !BACKEND_SETUP_ALLOW.has(f));
    assert.deepEqual(offenders, [], `test git backend setup is centralized: ${offenders.join(", ")}`);
  });
});
