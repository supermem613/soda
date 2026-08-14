import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

import { recordDirectGitSpawn } from "../../support/testBackend.js";

export interface InteropResult {
  status: number;
  stdout: string;
  stderr: string;
}

const MAX_BUFFER = 256 * 1024 * 1024;
const SUPPORT_DIR = path.dirname(fileURLToPath(import.meta.url));
const RUNNER_ROOT = path.resolve(SUPPORT_DIR, "..", "..", "..");
const CHILD_GIT_TRACE_ENV = "SODA_TEST_DESCENDANT_GIT_TRACE";
const CHILD_GIT_TRACE_LOADER = path.join(RUNNER_ROOT, "test", "support", "childGitTraceLoader.mjs");
let disabledHooksDir: string | null = null;

export function mkTempDir(prefix: string): string {
  return mkdtempSync(path.join(tmpdir(), prefix));
}

export function makeEnv(home: string): NodeJS.ProcessEnv {
  return {
    HOME: home,
    USERPROFILE: home,
    LOCALAPPDATA: path.join(home, "AppData", "Local"),
    GIT_CONFIG_NOSYSTEM: "1",
  };
}

function disabledHooksPath(): string {
  if (disabledHooksDir === null) {
    disabledHooksDir = mkTempDir("soda-no-hooks-").replace(/\\/g, "/");
    mkdirSync(disabledHooksDir, { recursive: true });
  }
  return disabledHooksDir;
}

function runProcess(tool: string, args: readonly string[], cwd: string, env: NodeJS.ProcessEnv): InteropResult {
  const started = performance.now();
  const childEnv = { ...process.env, ...env };
  delete childEnv.NODE_OPTIONS;
  delete childEnv.NODE_TEST_CONTEXT;
  delete childEnv.NODE_TEST_WORKER_ID;
  if (childEnv[CHILD_GIT_TRACE_ENV]) {
    childEnv.NODE_OPTIONS = `--import ${pathToFileURL(CHILD_GIT_TRACE_LOADER).href}`;
  }
  const result = spawnSync(tool, args, {
    cwd,
    encoding: "utf8",
    env: childEnv,
    maxBuffer: MAX_BUFFER,
    shell: false,
    windowsHide: true,
  });
  if (tool === "git") {
    recordDirectGitSpawn(performance.now() - started, {
      argv: args,
      cwd,
      status: result.status ?? -1,
      stdout: result.stdout ?? "",
      stderr: result.stderr ?? "",
    });
  }
  if (result.error) {
    throw result.error;
  }
  return {
    status: result.status ?? -1,
    stdout: result.stdout ?? "",
    stderr: result.stderr ?? "",
  };
}

export async function runGit(args: readonly string[], cwd: string, env: NodeJS.ProcessEnv): Promise<InteropResult> {
  return runProcess("git", args, cwd, env);
}

export async function runGitTrusted(args: readonly string[], cwd: string, env: NodeJS.ProcessEnv): Promise<InteropResult> {
  return runProcess(
    "git",
    ["-c", `core.hooksPath=${disabledHooksPath()}`, "-c", "soda.gitInterlock.allow=true", ...args],
    cwd,
    env,
  );
}

export async function runSd(args: readonly string[], cwd: string, env: NodeJS.ProcessEnv): Promise<InteropResult> {
  return runProcess(process.execPath, [path.join(RUNNER_ROOT, "dist", "cli.js"), ...args], cwd, env);
}

/** Run inline ESM under the descendant-git loader when the runner sets the trace env. */
export async function runNodeEsm(source: string, cwd: string, env: NodeJS.ProcessEnv): Promise<InteropResult> {
  return runProcess(process.execPath, ["--input-type=module", "-e", source], cwd, env);
}

const DESCENDANT_GIT_VERSION_SOURCE = [
  "import { spawnSync } from 'node:child_process';",
  "const r = spawnSync('git', ['--version'], { encoding: 'utf8' });",
  "if (r.status !== 0) {",
  "  process.stderr.write(r.stderr || '');",
  "  process.exit(r.status ?? 1);",
  "}",
].join(" ");

/** One child-process git call for runner descendant-accounting probes. */
export async function runDescendantGitVersionProbe(cwd: string, env: NodeJS.ProcessEnv): Promise<InteropResult> {
  return runNodeEsm(DESCENDANT_GIT_VERSION_SOURCE, cwd, env);
}
