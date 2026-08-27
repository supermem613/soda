import { fs } from "../platform/hostFs.js";
import path from "node:path";
import { detectSetupPlan, detectCheckPlan, type PackageManager } from "../workspace/ecosystem.js";
import { runSetup, runCheck, type CommandResult, type SetupTool } from "../platform/proc.js";
import { isRuntimeString } from "../domain/runtime-type.js";

export type SetupMode = "auto" | "install" | "off";

export interface SetupOptions {
  sparse?: boolean;
  sparsePaths?: string[];
  runSetup?: (tool: SetupTool, args: string[], cwd: string) => CommandResult;
}

export interface SetupOutcome {
  status: "installed" | "skipped" | "failed";
  reason: string;
  manager?: PackageManager;
  command?: string;
  hint?: string;
  nodeWarning?: string;
}

// Compare the repo's requested node major (from .nvmrc/.node-version) against the
// running node. Returns a warning string on mismatch, else undefined. Never throws.
function nodeVersionWarning(worktreePath: string): string | undefined {
  for (const file of [".nvmrc", ".node-version"]) {
    const p = path.join(worktreePath, file);
    if (!fs.existsSync(p)) {
      continue;
    }
    let requested: string;
    try {
      requested = fs.readFileSync(p, "utf8").trim();
    } catch {
      return undefined;
    }
    const wantMajor = requested.replace(/^v/, "").split(".")[0];
    const haveMajor = process.version.replace(/^v/, "").split(".")[0];
    if (wantMajor && wantMajor !== haveMajor) {
      return `${file} requests node ${requested} but the running node is ${process.version}; install may misbehave.`;
    }
    return undefined;
  }
  return undefined;
}

function isYarnBerryWorkspace(worktreePath: string): boolean {
  const packageJsonPath = path.join(worktreePath, "package.json");
  if (fs.existsSync(packageJsonPath)) {
    try {
      const packageJson = /* SAFETY: asserted as { packageManager?: unknown }. */ JSON.parse(fs.readFileSync(packageJsonPath, "utf8")) as { packageManager?: unknown };
      if (isRuntimeString(packageJson.packageManager)) {
        const version = packageJson.packageManager.replace(/^yarn@/, "");
        const major = Number.parseInt(version.split(".")[0] ?? "", 10);
        if (Number.isInteger(major) && major >= 2) {
          return true;
        }
      }
    } catch {
      // Fall through to other Yarn Berry markers below.
    }
  }
  return fs.existsSync(path.join(worktreePath, ".yarnrc.yml")) || fs.existsSync(path.join(worktreePath, ".yarn"));
}

function hasYarnWorkspaceTools(worktreePath: string): boolean {
  const yarnrcPath = path.join(worktreePath, ".yarnrc.yml");
  if (fs.existsSync(yarnrcPath)) {
    try {
      const yarnrc = fs.readFileSync(yarnrcPath, "utf8");
      if (yarnrc.includes("plugin-workspace-tools")) {
        return true;
      }
    } catch {
      // Fall through to plugin file detection below.
    }
  }
  return fs.existsSync(path.join(worktreePath, ".yarn", "plugins", "@yarnpkg", "plugin-workspace-tools.cjs"));
}

function scopedSetupPlan(worktreePath: string, plan: NonNullable<ReturnType<typeof detectSetupPlan>>, options: SetupOptions): { tool: SetupTool; args: string[]; command: string; manager: PackageManager } | null | undefined {
  if (!options.sparse || !options.sparsePaths || options.sparsePaths.length === 0) {
    return null;
  }
  if (plan.manager !== "yarn" || !isYarnBerryWorkspace(worktreePath)) {
    return null;
  }
  if (!hasYarnWorkspaceTools(worktreePath)) {
    return undefined;
  }
  const focusedArgs = ["workspaces", "focus", ...options.sparsePaths];
  if (plan.viaCorepack) {
    return {
      tool: "corepack",
      args: [plan.manager, ...focusedArgs],
      command: `corepack ${plan.manager} ${focusedArgs.join(" ")}`,
      manager: plan.manager,
    };
  }
  return {
    tool: plan.manager,
    args: focusedArgs,
    command: `${plan.manager} ${focusedArgs.join(" ")}`,
    manager: plan.manager,
  };
}

// Best-effort dependency bootstrap for a freshly created sidequest worktree.
// Never throws: a failed or skipped setup must not fail sidequest creation.
export function runSidequestSetup(worktreePath: string, mode: SetupMode, options: SetupOptions = {}): SetupOutcome {
  const runSetupCommand = options.runSetup ?? runSetup;
  if (mode === "off") {
    return { status: "skipped", reason: "sidequest.setup is off" };
  }
  const plan = detectSetupPlan(worktreePath);
  if (!plan) {
    if (mode === "install") {
      return { status: "failed", reason: "sidequest.setup=install but no supported Node project was detected" };
    }
    return { status: "skipped", reason: "no supported Node project detected" };
  }
  const nodeWarning = nodeVersionWarning(worktreePath);
  if (plan.hintOnly) {
    return { status: "skipped", reason: plan.reason, manager: plan.manager, hint: `${plan.manager} ${plan.installArgs.join(" ")}`, nodeWarning };
  }
  const scoped = scopedSetupPlan(worktreePath, plan, options);
  if (scoped === undefined) {
    return {
      status: "failed",
      reason: "sparse Yarn Berry workspace requires @yarnpkg/plugin-workspace-tools for yarn workspaces focus",
      manager: "yarn",
      command: `yarn workspaces focus ${options.sparsePaths?.join(" ") ?? ""}`.trim(),
      nodeWarning,
    };
  }
  if (scoped === null) {
    const defaultTool: SetupTool = plan.viaCorepack ? "corepack" : plan.manager;
    const defaultArgs = plan.viaCorepack ? [plan.manager, ...plan.installArgs] : plan.installArgs;
    const defaultCommand = `${defaultTool} ${defaultArgs.join(" ")}`;
    let result;
    try {
      result = runSetupCommand(defaultTool, defaultArgs, worktreePath);
    } catch (err) {
      return { status: "failed", reason: err instanceof Error ? err.message : String(err), manager: plan.manager, command: defaultCommand, nodeWarning };
    }
    if (result.status === 0) {
      return { status: "installed", reason: plan.reason, manager: plan.manager, command: defaultCommand, nodeWarning };
    }
    if (result.status === 124) {
      return { status: "failed", reason: "dependency install timed out", manager: plan.manager, command: defaultCommand, nodeWarning };
    }
    return { status: "failed", reason: result.stderr.trim() || `install exited ${result.status}`, manager: plan.manager, command: defaultCommand, nodeWarning };
  }
  const { tool, args, command, manager } = scoped;
  let result;
  try {
    result = runSetupCommand(tool, args, worktreePath);
  } catch (err) {
    return { status: "failed", reason: err instanceof Error ? err.message : String(err), manager, command, nodeWarning };
  }
  if (result.status === 0) {
    return { status: "installed", reason: plan.reason, manager, command, nodeWarning };
  }
  if (result.status === 124) {
    return { status: "failed", reason: "dependency install timed out", manager, command, nodeWarning };
  }
  return { status: "failed", reason: result.stderr.trim() || `install exited ${result.status}`, manager, command, nodeWarning };
}

export interface FinishCheckOutcome {
  status: "passed" | "skipped" | "failed";
  reason: string;
  command?: string;
  manager?: PackageManager;
  exitCode?: number;
  timedOut?: boolean;
  durationMs?: number;
  stdout?: string;
  stderr?: string;
}

function truncateCheckOutput(text: string): string {
  const cap = 4000;
  const trimmed = text.trim();
  return trimmed.length > cap ? trimmed.slice(-cap) : trimmed;
}

export function finishCheckTimeoutMs(tool: string, args: string[]): number {
  // Long budget is shared by perf-gate and full-repo ci. Measured host evidence
  // killed npm run ci at 600031ms under finishCheck while the suite was still
  // running; the existing long budget is 1_800_000 (already shipped for
  // perf-gate). Default stays 600_000 for short checks.
  const longRunningNpmScript =
    tool === "npm" &&
    args[0] === "run" &&
    (args[1] === "perf-gate" || args[1] === "ci");
  return longRunningNpmScript ? 1_800_000 : 600_000;
}

// Run the configured sidequest.finishCheck in the refreshed sidequest worktree
// before finish folds it into origin. off/unset skips; auto resolves a real
// test script via detectCheckPlan and skips loudly when there is none; any
// other value is an explicit command split on whitespace. A non-zero exit or a
// timeout (status 124) is a hard failure the caller must block on.
export function runSidequestCheck(worktreePath: string, configured: string | undefined): FinishCheckOutcome {
  if (!configured || configured === "off") {
    return { status: "skipped", reason: "sidequest.finishCheck is off" };
  }
  let tool: string;
  let args: string[];
  let manager: PackageManager | undefined;
  if (configured === "auto") {
    const plan = detectCheckPlan(worktreePath);
    if (!plan) {
      return { status: "skipped", reason: "no test script detected" };
    }
    tool = plan.manager;
    args = plan.runArgs;
    manager = plan.manager;
  } else {
    const tokens = configured.trim().split(/\s+/);
    tool = tokens[0];
    args = tokens.slice(1);
  }
  const command = [tool, ...args].join(" ");
  const started = Date.now();
  const result = runCheck(tool, args, worktreePath, finishCheckTimeoutMs(tool, args));
  const durationMs = Date.now() - started;
  if (result.status === 0) {
    return { status: "passed", reason: "finish check passed", command, manager, exitCode: 0, timedOut: false, durationMs };
  }
  const timedOut = result.status === 124;
  return {
    status: "failed",
    reason: timedOut ? "finish check timed out" : `finish check exited with code ${result.status}`,
    command,
    manager,
    exitCode: result.status,
    timedOut,
    durationMs,
    stdout: truncateCheckOutput(result.stdout),
    stderr: truncateCheckOutput(result.stderr),
  };
}

export interface FinishCheckPlan {
  configured: boolean;
  mode: "off" | "auto" | "explicit";
  command: string | null;
  cwd: string;
}

// Resolve what runSidequestCheck WOULD run without executing it, so the finish
// dry-run can surface the gate command before an operator commits to it.
// detectCheckPlan only reads package.json, so planning stays non-mutating. auto
// with no detectable test script reports a null command, mirroring the loud
// skip runSidequestCheck performs at finish time.
export function planSidequestCheck(worktreePath: string, configured: string | undefined): FinishCheckPlan {
  if (!configured || configured === "off") {
    return { configured: false, mode: "off", command: null, cwd: worktreePath };
  }
  if (configured === "auto") {
    const plan = detectCheckPlan(worktreePath);
    return {
      configured: true,
      mode: "auto",
      command: plan ? [plan.manager, ...plan.runArgs].join(" ") : null,
      cwd: worktreePath,
    };
  }
  return { configured: true, mode: "explicit", command: configured.trim(), cwd: worktreePath };
}
