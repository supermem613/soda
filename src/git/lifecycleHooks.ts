import path from "node:path";
import { fs } from "../platform/hostFs.js";
import { resolveRepoHooksPath, runProcessCommand } from "../platform/proc.js";
import { ConfigResolver } from "../config/resolver.js";
import { isRuntimeNumber, isRuntimeString } from "../domain/runtime-type.js";

/**
 * Whether the repo lets sd run lifecycle hooks at all. Defaults to enabled, so
 * a repo that never sets the key keeps the boundary behavior.
 */
export function lifecycleHooksEnabled(opts: { repoRoot: string; workspaceDir: string; homeDir: string }): boolean {
  const entry = new ConfigResolver(opts).resolve("lifecycleHooks.enabled");
  return (entry?.value ?? "true").trim().toLowerCase() !== "false";
}

export interface LifecycleHookEntry {
  hook: string;
  ran: boolean;
  exitCode: number;
  durationMs: number;
  outputPreview: string;
  skipped?: "flag" | "preview" | "missing" | "config";
}

export interface RunLifecycleHookOpts {
  noHooks?: boolean;
  preview?: boolean;
  /**
   * Whether `lifecycleHooks.enabled` permits running hooks for this repo.
   * Required, not optional: a new verb boundary that forgot to resolve the key
   * would otherwise silently ignore a repo's configured opt-out.
   */
  configEnabled: boolean;
  argv?: string[];
}

let cachedHookShell: string | null | undefined;
let lifecycleHookProcessObserverForTests: (() => void) | undefined;

/** Test-only observer for verifying that a lifecycle hook process was attempted. */
export function setLifecycleHookProcessObserverForTests(observer?: () => void): void {
  lifecycleHookProcessObserverForTests = observer;
}

/**
 * Lifecycle hooks are shell scripts, and on Windows they must run under the
 * `sh` that Git itself ships. The generic resolver behind runProcessCommand is
 * built for setup tools and its last resort is WSL bash, which cannot execute a
 * script addressed by a Windows path and exits 127. Derive the shell from the
 * active git installation so the hook runs the same way git would run it.
 *
 * Resolution is memoized per process: this costs one `git --exec-path` spawn at
 * the first verb boundary that runs a hook, never one per git call.
 */
function resolveHookShell(cwd: string): string | null {
  if (cachedHookShell !== undefined) {
    return cachedHookShell;
  }
  if (process.platform !== "win32") {
    cachedHookShell = null;
    return cachedHookShell;
  }

  const execPath = runProcessCommand("git", ["--exec-path"], cwd);
  const reported = isRuntimeString(execPath.stdout) ? execPath.stdout.trim() : "";
  if (reported) {
    let dir = reported.replace(/\//g, path.sep);
    for (let depth = 0; depth < 4; depth += 1) {
      dir = path.dirname(dir);
      for (const relative of [["bin", "sh.exe"], ["usr", "bin", "sh.exe"]]) {
        const candidate = path.join(dir, ...relative);
        if (fs.existsSync(candidate)) {
          cachedHookShell = candidate;
          return cachedHookShell;
        }
      }
    }
  }

  cachedHookShell = null;
  return cachedHookShell;
}

function runHookProcess(hookPath: string, argv: string[], cwd: string) {
  const shell = resolveHookShell(cwd);
  if (shell) {
    return runProcessCommand(shell, [hookPath.replace(/\\/g, "/"), ...argv], cwd);
  }
  return runProcessCommand(hookPath, argv, cwd);
}

export function runLifecycleHook(
  cwd: string,
  hookName: string,
  argv: string[] = [],
  opts: RunLifecycleHookOpts,
): LifecycleHookEntry {
  if (opts.noHooks) {
    return {
      hook: hookName,
      ran: false,
      exitCode: 0,
      durationMs: 0,
      outputPreview: "",
      skipped: "flag",
    };
  }
  if (!opts.configEnabled) {
    return {
      hook: hookName,
      ran: false,
      exitCode: 0,
      durationMs: 0,
      outputPreview: "",
      skipped: "config",
    };
  }
  if (opts.preview) {
    return {
      hook: hookName,
      ran: false,
      exitCode: 0,
      durationMs: 0,
      outputPreview: "",
      skipped: "preview",
    };
  }

  const hooksDir = resolveRepoHooksPath(cwd);
  const hookPath = path.join(hooksDir, hookName);
  if (!fs.existsSync(hookPath) || !fs.statSync(hookPath).isFile()) {
    return {
      hook: hookName,
      ran: false,
      exitCode: 0,
      durationMs: 0,
      outputPreview: "",
      skipped: "missing",
    };
  }

  const started = performance.now();
  lifecycleHookProcessObserverForTests?.();
  const result = runHookProcess(hookPath, argv.length > 0 ? argv : [], cwd);
  const stdout = isRuntimeString(result.stdout) ? result.stdout : "";
  const stderr = isRuntimeString(result.stderr) ? result.stderr : "";
  const outputPreview = [stdout, stderr].filter((part) => part.trim() !== "").join("\n").trim();
  const exitCode = isRuntimeNumber(result.status) ? result.status : result.error ? 1 : 0;

  return {
    hook: hookName,
    ran: true,
    exitCode,
    durationMs: Math.max(0, Math.round(performance.now() - started)),
    outputPreview,
  };
}
