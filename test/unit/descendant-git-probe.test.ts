import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { existsSync } from "node:fs";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import test from "node:test";

const CHILD_GIT_TRACE_ENV = "SODA_TEST_DESCENDANT_GIT_TRACE";

function repositoryRoot(): string {
  const current = process.cwd();
  if (path.basename(current) === "compiled" && path.basename(path.dirname(current)) === "test-results") {
    return path.resolve(current, "..", "..");
  }
  return current;
}

// Minimal child-git producer for runner descendant accounting. Keep this file
// free of sd init and fixture builders so the accounting unit stays cheap.
test("child process git is observed on the descendant trace", () => {
  const root = repositoryRoot();
  const loader = path.join(root, "test", "support", "childGitTraceLoader.mjs");
  assert.equal(existsSync(loader), true, `missing loader at ${loader}`);

  const env = { ...process.env };
  delete env.NODE_OPTIONS;
  delete env.NODE_TEST_CONTEXT;
  delete env.NODE_TEST_WORKER_ID;
  if (env[CHILD_GIT_TRACE_ENV]) {
    env.NODE_OPTIONS = `--import ${pathToFileURL(loader).href}`;
  }

  const child = spawnSync(
    process.execPath,
    [
      "--input-type=module",
      "-e",
      "import { spawnSync } from 'node:child_process'; const r = spawnSync('git', ['--version'], { encoding: 'utf8' }); if (r.status !== 0) { process.stderr.write(r.stderr || ''); process.exit(r.status ?? 1); }",
    ],
    { cwd: root, env, encoding: "utf8", windowsHide: true },
  );
  assert.equal(child.status, 0, child.stderr || child.stdout);
});
