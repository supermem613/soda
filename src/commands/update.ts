import { existsSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { successEnvelope, formatRawError } from "../formatters/index.js";
import { runGitRaw, selfUpdate, selfBuild } from "../platform/proc.js";

type CommandResult = {
  stdout: string;
  stderr: string;
};

export type UpdateDeps = {
  repoRoot?: string;
  isGitRepo?: (dir: string) => boolean;
  execCommand?: (command: string, args: string[], cwd: string) => Promise<CommandResult>;
};

export type UpdateResult = {
  repoRoot: string;
  beforeRevision: string | null;
  afterRevision: string | null;
  pulled: boolean;
  alreadyUpToDate: boolean;
  installed: boolean;
  built: boolean;
};

function defaultIsGitRepo(dir: string): boolean {
  return existsSync(join(dir, ".git"));
}

function repoRootFromModule(): string {
  return dirname(dirname(dirname(fileURLToPath(import.meta.url))));
}

// Self-update goes through the platform's NAMED ops (no open-ended spawn): git
// rev-parse via runGitRaw, the fast-forward pull via selfUpdate, deps+build via
// selfBuild. Tests inject execCommand to model the git revision without any
// subprocess.
async function defaultExecCommand(command: string, args: string[], cwd: string): Promise<CommandResult> {
  if (command === "git") {
    const r = runGitRaw(args, { cwd });
    return { stdout: r.stdout.toString("utf8"), stderr: r.stderr };
  }
  throw new Error(`Unsupported command: ${command}`);
}

async function currentRevision(execCommand: NonNullable<UpdateDeps["execCommand"]>, repoRoot: string): Promise<string | null> {
  const result = await execCommand("git", ["rev-parse", "HEAD"], repoRoot);
  return result.stdout.trim() || null;
}

export function gitPullMadeNoChanges(output: string): boolean {
  return /already up[- ]to[- ]date\.?/i.test(output);
}

export async function runSelfUpdate(deps: UpdateDeps = {}): Promise<UpdateResult> {
  const repoRoot = deps.repoRoot ?? repoRootFromModule();
  const isGitRepo = deps.isGitRepo ?? defaultIsGitRepo;
  const execCommand = deps.execCommand ?? defaultExecCommand;

  if (!isGitRepo(repoRoot)) {
    throw new Error("Soda install directory is not a git repo. Reinstall by cloning the repository, then run npm install and npm link.");
  }

  const beforeRevision = await currentRevision(execCommand, repoRoot);
  const updateResult = selfUpdate(repoRoot);
  if (updateResult.status !== 0) {
    throw new Error(updateResult.stderr || updateResult.stdout || "Self-update failed.");
  }
  const afterRevision = await currentRevision(execCommand, repoRoot);
  const alreadyUpToDate = beforeRevision === afterRevision;

  if (alreadyUpToDate) {
    return {
      repoRoot,
      beforeRevision,
      afterRevision,
      pulled: false,
      alreadyUpToDate: true,
      installed: false,
      built: false,
    };
  }

  const buildResult = selfBuild(repoRoot);
  if (buildResult.status !== 0) {
    throw new Error(buildResult.stderr || buildResult.stdout || "Self-build failed.");
  }
  return {
    repoRoot,
    beforeRevision,
    afterRevision,
    pulled: true,
    alreadyUpToDate: false,
    installed: true,
    built: true,
  };
}

export async function updateCommand(deps: UpdateDeps = {}): Promise<void> {
  try {
    const result = await runSelfUpdate(deps);
    process.stdout.write(successEnvelope("update", result));
  } catch (err: unknown) {
    const hint = err instanceof Error ? err.message : String(err);
    process.stdout.write(formatRawError("update", "UPDATE_FAILED", hint));
    process.exitCode = 1;
  }
}
