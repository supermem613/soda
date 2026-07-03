import { fs } from "../platform/hostFs.js";
import path from "node:path";
import { detectSetupPlan, type PackageManager } from "../workspace/ecosystem.js";
import { runSetup } from "../platform/proc.js";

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
