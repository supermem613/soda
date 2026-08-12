import { fs } from "../platform/hostFs.js";
import { join } from "node:path";
import { successEnvelope, formatRawError } from "../formatters/index.js";
import { runGitRaw, runNpm } from "../platform/proc.js";
import { findSodaRoot, moduleDir } from "../platform/installRoot.js";
import { createProgressRenderer, type ProgressEvent } from "../cli/progress.js";

type CommandResult = {
  // Production always sets status. DI tests may omit it; missing means 0.
  status?: number;
  stdout: string;
  stderr: string;
};

export type UpdateDeps = {
  repoRoot?: string;
  isGitRepo?: (dir: string) => boolean;
  execCommand?: (command: string, args: string[], cwd: string) => Promise<CommandResult>;
  onProgress?: (event: ProgressEvent) => void;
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
  return fs.existsSync(join(dir, ".git"));
}

function repoRootFromModule(): string {
  return findSodaRoot(moduleDir(import.meta.url));
}

function requireCommandOk(result: CommandResult, label: string): void {
  const status = result.status ?? 0;
  if (status === 0) {
    return;
  }
  const detail = (result.stderr || result.stdout || `exit ${status}`).trim();
  throw new Error(`${label} failed: ${detail}`);
}

async function defaultExecCommand(command: string, args: string[], cwd: string): Promise<CommandResult> {
  if (command === "git") {
    const r = runGitRaw(args, { cwd });
    return { status: r.status, stdout: r.stdout.toString("utf8"), stderr: r.stderr };
  }
  if (command === "npm") {
    const r = runNpm(args, cwd);
    return { status: r.status, stdout: r.stdout, stderr: r.stderr };
  }
  throw new Error(`Unsupported command: ${command}`);
}

async function currentRevision(execCommand: NonNullable<UpdateDeps["execCommand"]>, repoRoot: string): Promise<string | null> {
  const result = await execCommand("git", ["rev-parse", "HEAD"], repoRoot);
  requireCommandOk(result, "git rev-parse HEAD");
  return result.stdout.trim() || null;
}

export function gitPullMadeNoChanges(output: string): boolean {
  return /already up[- ]to[- ]date\.?/i.test(output);
}

function emitUpdateProgress(onProgress: UpdateDeps["onProgress"], phase: ProgressEvent["phase"], message: string): void {
  onProgress?.({ command: "update", phase, message });
}

export async function runSelfUpdate(deps: UpdateDeps = {}): Promise<UpdateResult> {
  const repoRoot = deps.repoRoot ?? repoRootFromModule();
  const isGitRepo = deps.isGitRepo ?? defaultIsGitRepo;
  const execCommand = deps.execCommand ?? defaultExecCommand;
  const onProgress = deps.onProgress;

  if (!isGitRepo(repoRoot)) {
    throw new Error("Soda install directory is not a git repo. Reinstall by cloning the repository, then run npm install and npm link.");
  }

  const beforeRevision = await currentRevision(execCommand, repoRoot);
  // Self-update can sit on git pull / npm for seconds; announce each phase on stderr.
  emitUpdateProgress(onProgress, "fetch", "pulling latest soda");
  // Unchanged HEAD is not success by itself. Only a zero-exit pull may claim alreadyUpToDate.
  const pull = await execCommand("git", ["pull", "--ff-only"], repoRoot);
  requireCommandOk(pull, "git pull");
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

  emitUpdateProgress(onProgress, "install", "installing dependencies");
  const install = await execCommand("npm", ["install", "--no-audit", "--no-fund"], repoRoot);
  requireCommandOk(install, "npm install");
  emitUpdateProgress(onProgress, "build", "building soda");
  const build = await execCommand("npm", ["run", "build"], repoRoot);
  requireCommandOk(build, "npm run build");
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
  const renderer = createProgressRenderer({
    err: process.stderr,
    isTTY: process.stderr.isTTY,
    columns: process.stderr.columns,
  });
  try {
    const result = await runSelfUpdate({
      ...deps,
      onProgress: (event) => {
        deps.onProgress?.(event);
        renderer.emit(event);
      },
    });
    process.stdout.write(successEnvelope("update", result));
  } catch (err: unknown) {
    const hint = err instanceof Error ? err.message : String(err);
    process.stdout.write(formatRawError("update", "UPDATE_FAILED", hint));
    process.exitCode = 1;
  } finally {
    renderer.done();
  }
}
