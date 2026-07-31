import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

import { recordDirectGitSpawn } from "../../support/testBackend.js";

export interface InteropResult {
  status: number;
  stdout: string;
  stderr: string;
}

const MAX_BUFFER = 256 * 1024 * 1024;
const SUPPORT_DIR = path.dirname(fileURLToPath(import.meta.url));
const RUNNER_ROOT = path.resolve(SUPPORT_DIR, "..", "..", "..");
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
