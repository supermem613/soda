import { fs } from "../platform/hostFs.js";
import path from "node:path";
import { detectSetupPlan, detectCheckPlan, type PackageManager } from "../workspace/ecosystem.js";
import { runSetup, runCheck } from "../platform/proc.js";

export type SetupMode = "auto" | "install" | "off";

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

// Best-effort dependency bootstrap for a freshly created sidequest worktree.
// Never throws: a failed or skipped setup must not fail sidequest creation.
export function runSidequestSetup(worktreePath: string, mode: SetupMode): SetupOutcome {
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
  // Honor a repo's pinned packageManager by running through Corepack; otherwise
  // invoke the detected manager directly.
  const tool = plan.viaCorepack ? "corepack" : plan.manager;
  const args = plan.viaCorepack ? [plan.manager, ...plan.installArgs] : plan.installArgs;
  const command = `${tool} ${args.join(" ")}`;
  const nodeWarning = nodeVersionWarning(worktreePath);
  if (plan.hintOnly) {
    return { status: "skipped", reason: plan.reason, manager: plan.manager, hint: command, nodeWarning };
  }
  let result;
  try {
    result = runSetup(tool, args, worktreePath);
  } catch (err) {
    return { status: "failed", reason: err instanceof Error ? err.message : String(err), manager: plan.manager, command, nodeWarning };
  }
  if (result.status === 0) {
    return { status: "installed", reason: plan.reason, manager: plan.manager, command, nodeWarning };
  }
  if (result.status === 124) {
    return { status: "failed", reason: "dependency install timed out", manager: plan.manager, command, nodeWarning };
  }
  return { status: "failed", reason: result.stderr.trim() || `install exited ${result.status}`, manager: plan.manager, command, nodeWarning };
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
  const result = runCheck(tool, args, worktreePath);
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
