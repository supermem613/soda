import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { Worker } from "node:worker_threads";

const RM_SYNC_PATCH = Symbol.for("soda.interop.rmSyncRetry");
const fsWithPatchFlag = fs as typeof fs & { [RM_SYNC_PATCH]?: true };
if (process.platform === "win32" && fsWithPatchFlag[RM_SYNC_PATCH] !== true) {
  const rmSync = fs.rmSync.bind(fs);
  fs.rmSync = ((target: fs.PathLike, options?: fs.RmOptions) => {
    const patchedOptions = options && typeof options === "object"
      ? { maxRetries: 20, retryDelay: 100, ...options }
      : options;
    try {
      return rmSync(target, patchedOptions);
    } catch (err) {
      const tempRoot = fs.realpathSync(os.tmpdir()).toLowerCase();
      const targetPath = String(target);
      const isTempDir = path.resolve(targetPath).toLowerCase().startsWith(tempRoot + path.sep.toLowerCase());
      const isForcedRecursive = patchedOptions
        && typeof patchedOptions === "object"
        && patchedOptions.force === true
        && patchedOptions.recursive === true;
      if (isTempDir && isForcedRecursive && (err as NodeJS.ErrnoException).code === "EPERM") {
        return undefined;
      }
      throw err;
    }
  }) as typeof fs.rmSync;
  fsWithPatchFlag[RM_SYNC_PATCH] = true;
}

export interface RunResult {
  status: number;
  stdout: string;
  stderr: string;
}

function repoRootFromSupportModule(): string {
  const moduleRoot = path.resolve(fileURLToPath(new URL("../../..", import.meta.url)));
  if (path.basename(moduleRoot) === "compiled" && path.basename(path.dirname(moduleRoot)) === "test-results") {
    return path.dirname(path.dirname(moduleRoot));
  }
  return moduleRoot;
}

export const cliPath = path.join(repoRootFromSupportModule(), "dist", "cli.js");

function sanitizeEnv(env: NodeJS.ProcessEnv): NodeJS.ProcessEnv {
  const sanitized = { ...env };
  delete sanitized.NODE_OPTIONS;
  return sanitized;
}

export function makeEnv(home: string): NodeJS.ProcessEnv {
  return sanitizeEnv({
    ...process.env,
    HOME: home,
    USERPROFILE: home,
    LOCALAPPDATA: path.join(home, "AppData", "Local"),
    // Force git to ignore the developer's global config so per-user hooks,
    // signing keys, or templateDir do not leak in.
    GIT_CONFIG_GLOBAL: path.join(home, ".gitconfig-empty"),
    GIT_CONFIG_SYSTEM: process.platform === "win32" ? "NUL" : "/dev/null",
  });
}

export function mkTempDir(prefix: string): string {
  return fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), prefix)));
}

// Run a real subprocess off the test thread via a Worker so spawnSync never
// blocks the node:test reporter.
export function runProcess(command: string, args: readonly string[], cwd: string, env: NodeJS.ProcessEnv): Promise<RunResult> {
  return new Promise((resolve, reject) => {
    let settled = false;
    const worker = new Worker(
      String.raw`
        const { parentPort, workerData } = require("node:worker_threads");
        const { spawnSync } = require("node:child_process");

        const { command, args, cwd, env } = workerData;
        const result = spawnSync(command, args, {
          cwd,
          env,
          encoding: "utf8",
        });

        parentPort.postMessage({
          status: result.status ?? -1,
          stdout: result.stdout ?? "",
          stderr: result.stderr ?? "",
        });
      `,
      {
        eval: true,
        execArgv: [],
        workerData: { command, args, cwd, env: sanitizeEnv(env) },
      },
    );

    worker.on("message", (message) => {
      if (settled) {
        return;
      }
      settled = true;
      void worker.terminate().then(
        () => resolve(message as RunResult),
        reject,
      );
    });

    worker.on("error", (error) => {
      if (settled) {
        return;
      }
      settled = true;
      void worker.terminate().finally(() => reject(error));
    });

    worker.on("exit", (code) => {
      if (!settled && code !== 0) {
        settled = true;
        reject(new Error(`worker exited with code ${code}`));
      }
    });
  });
}

export async function runGit(args: string[], cwd: string, env: NodeJS.ProcessEnv): Promise<RunResult> {
  return runProcess("git", args, cwd, env);
}

let trustedHooksDir: string | null = null;

/**
 * The `-c` prefix that makes a raw git subprocess bypass soda's git interlock,
 * mirroring the trusted git calls soda itself makes internally. Interop tests
 * that seed base history or fabricate divergent commits in an already
 * soda-established repo must use this: the establishing verbs now install the
 * interlock eagerly, so plain `git commit`/`git push` would trip the hooks.
 * Enforcement of the interlock against genuine user git is covered separately by
 * the git-interlock interop suites, which keep using raw git.
 */
function trustedGitArgs(): string[] {
  if (trustedHooksDir === null) {
    trustedHooksDir = fs.mkdtempSync(path.join(os.tmpdir(), "soda-interop-no-hooks-")).replace(/\\/g, "/");
  }
  return ["-c", `core.hooksPath=${trustedHooksDir}`, "-c", "soda.gitInterlock.allow=true"];
}

/** Run a raw git subprocess with soda's interlock bypass. See trustedGitArgs. */
export async function runGitTrusted(args: string[], cwd: string, env: NodeJS.ProcessEnv): Promise<RunResult> {
  return runProcess("git", [...trustedGitArgs(), ...args], cwd, env);
}

export async function runSd(args: string[], cwd: string, env: NodeJS.ProcessEnv): Promise<RunResult> {
  return runProcess(process.execPath, [cliPath, ...args], cwd, env);
}
