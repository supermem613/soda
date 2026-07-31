import type { CommandResult, GitBackend, ProcResult, ProcRunOpts, SetupTool, WindowLaunch } from "../../src/platform/proc.js";
import { realRunCheck, setGitBackend } from "../../src/platform/proc.js";
import { RealGitBackend } from "../../src/platform/realGitBackend.js";
import { MemGitBackend } from "./memorypal/backend.js";

export type TestPal = "memory" | "production";

type RecordedCall = string[];

interface RunnerBackendExtras {
  drainCalls(): string[][];
  rejectNextPushes(remoteRoot: string, branch: string, count: number): void;
  cloneRepoState(fromRoot: string, toRoot: string): void;
}

class RecordingGitBackend implements GitBackend {
  private readonly calls: RecordedCall[] = [];
  private readonly innerRecordsCalls: boolean;
  private spawns = 0;

  constructor(private readonly inner: GitBackend) {
    const candidate = inner as GitBackend & Partial<RunnerBackendExtras>;
    this.innerRecordsCalls = typeof candidate.drainCalls === "function";
  }

  run(args: string[], opts: ProcRunOpts): ProcResult {
    this.record(args);
    return this.inner.run(args, opts);
  }

  async runAsync(args: string[], opts: ProcRunOpts): Promise<ProcResult> {
    this.record(args);
    return this.inner.runAsync ? this.inner.runAsync(args, opts) : this.inner.run(args, opts);
  }

  runUserGit(args: string[], opts: ProcRunOpts): ProcResult {
    if (!this.inner.runUserGit) {
      throw new Error("runner backend does not support user git");
    }
    this.record(["user-git", ...args]);
    return this.inner.runUserGit(args, opts);
  }

  readHead(repoRoot: string): { sha: string | null; ref: string | null } {
    return this.inner.readHead(repoRoot);
  }

  hasRepo(repoRoot: string): boolean {
    return this.inner.hasRepo?.(repoRoot) ?? true;
  }

  init(repoRoot: string, opts: ProcRunOpts): CommandResult {
    this.record(["init", repoRoot]);
    return this.inner.init ? this.inner.init(repoRoot, opts) : this.commandResult(this.inner.run(["init"], { ...opts, cwd: repoRoot }));
  }

  clone(repoUrl: string, targetPath: string, opts: ProcRunOpts): CommandResult {
    this.record(["clone", repoUrl, targetPath]);
    return this.inner.clone ? this.inner.clone(repoUrl, targetPath, opts) : this.commandResult(this.inner.run(["clone", repoUrl, targetPath], opts));
  }

  connect(repoUrl: string, repoRoot: string, opts: ProcRunOpts): CommandResult {
    this.record(["remote", "connect", repoUrl, repoRoot]);
    return this.inner.connect
      ? this.inner.connect(repoUrl, repoRoot, opts)
      : this.commandResult(this.inner.run(["remote", "add", "origin", repoUrl], { ...opts, cwd: repoRoot }));
  }

  selfUpdate(repoRoot: string): CommandResult {
    if (!this.inner.selfUpdate) {
      throw new Error("runner backend does not support selfUpdate");
    }
    return this.inner.selfUpdate(repoRoot);
  }

  selfBuild(repoRoot: string): CommandResult {
    if (!this.inner.selfBuild) {
      throw new Error("runner backend does not support selfBuild");
    }
    return this.inner.selfBuild(repoRoot);
  }

  launchWindow(url: string): WindowLaunch {
    if (!this.inner.launchWindow) {
      throw new Error("runner backend does not support launchWindow");
    }
    return this.inner.launchWindow(url);
  }

  runSetup(tool: SetupTool, args: string[], cwd: string): CommandResult {
    if (!this.inner.runSetup) {
      throw new Error("runner backend does not support runSetup");
    }
    return this.inner.runSetup(tool, args, cwd);
  }

  runCheck(tool: string, args: string[], cwd: string, timeoutMs = 600000, env?: NodeJS.ProcessEnv): CommandResult {
    if (this.inner.runCheck) {
      return this.inner.runCheck(tool, args, cwd, timeoutMs, env);
    }
    return realRunCheck(tool, args, cwd, timeoutMs, env);
  }

  drainCalls(): string[][] {
    const candidate = this.inner as GitBackend & Partial<RunnerBackendExtras>;
    const innerCalls = typeof candidate.drainCalls === "function"
      ? candidate.drainCalls()
      : [];
    const calls = [...this.calls, ...innerCalls.map((args) => [...args])];
    this.calls.length = 0;
    return calls;
  }

  rejectNextPushes(remoteRoot: string, branch: string, count: number): void {
    const reject = (this.inner as GitBackend & Partial<RunnerBackendExtras>).rejectNextPushes;
    if (!reject) {
      throw new Error("runner backend does not support forced push rejections");
    }
    reject.call(this.inner, remoteRoot, branch, count);
  }

  cloneRepoState(fromRoot: string, toRoot: string): void {
    const cloneRepoState = (this.inner as GitBackend & Partial<RunnerBackendExtras>).cloneRepoState;
    if (!cloneRepoState) {
      throw new Error("runner backend does not support repo-state cloning");
    }
    cloneRepoState.call(this.inner, fromRoot, toRoot);
  }

  private commandResult(result: ProcResult): CommandResult {
    return { status: result.status, stdout: result.stdout.toString("utf8"), stderr: result.stderr };
  }

  private record(args: string[]): void {
    this.spawns += 1;
    if (!this.innerRecordsCalls) {
      this.calls.push([...args]);
    }
  }

  /**
   * How many times this backend was asked to invoke git for the current file.
   *
   * On the production PAL each of these is a real process, and process creation
   * dominates contract cost. Unlike wall time the count is exact and does not
   * move with machine load, which is what makes it usable as a budget.
   */
  spawnCount(): number {
    return this.spawns;
  }
}

let activeRunnerBackend: RecordingGitBackend | null = null;
let activeRunnerPal: TestPal | null = null;
let directGitSpawns = 0;

function requireRunnerBackend(): RecordingGitBackend {
  if (!activeRunnerBackend) {
    throw new Error("runner git backend has not been installed");
  }
  return activeRunnerBackend;
}

export const testGitBackend = {
  run(args: string[], opts: ProcRunOpts): ProcResult {
    return requireRunnerBackend().run(args, opts);
  },
  init(repoRoot: string, opts: ProcRunOpts = { cwd: repoRoot }): CommandResult {
    return requireRunnerBackend().init(repoRoot, opts);
  },
  clone(repoUrl: string, targetPath: string, opts: ProcRunOpts): CommandResult {
    return requireRunnerBackend().clone(repoUrl, targetPath, opts);
  },
  drainCalls(): string[][] {
    return requireRunnerBackend().drainCalls();
  },
  rejectNextPushes(remoteRoot: string, branch: string, count: number): void {
    requireRunnerBackend().rejectNextPushes(remoteRoot, branch, count);
  },
  cloneRepoState(fromRoot: string, toRoot: string): void {
    requireRunnerBackend().cloneRepoState(fromRoot, toRoot);
  },
};

export function installRunnerGitBackend(pal: TestPal): GitBackend {
  let backend: GitBackend;
  if (pal === "production") {
    backend = new RealGitBackend();
  } else if (pal === "memory") {
    backend = new MemGitBackend();
  } else {
    throw new Error(`invalid test PAL: ${String(pal)}`);
  }
  activeRunnerBackend = new RecordingGitBackend(backend);
  activeRunnerPal = pal;
  directGitSpawns = 0;
  setGitBackend(activeRunnerBackend);
  return activeRunnerBackend;
}

export function currentTestPal(): TestPal {
  if (!activeRunnerPal) {
    throw new Error("runner git backend has not been installed");
  }
  return activeRunnerPal;
}

/**
 * Record a git process a fixture started itself, outside soda's backend.
 *
 * Fixture setup spawns real git without going through the installed backend, so
 * it was invisible to the budget even though every one of those calls is a real
 * process costing the same ~90ms. Counting it here keeps the budget honest about
 * total contract process cost: a card that drives no sd lifecycle can still be
 * expensive, and hiding that cost made "0 spawns" claims misleading.
 */
export function recordDirectGitSpawn(): void {
  directGitSpawns += 1;
}

/**
 * Git processes started for the current file, whether soda asked for them or a
 * fixture spawned them directly. The runner reports it per file so contract cost
 * can be budgeted in spawns, which are exact, rather than in wall time, which is
 * not.
 *
 * One class of process is still invisible: a test that launches the sd CLI as a
 * child process pays for the git that child spawns, but that happens in another
 * process and cannot be observed from here.
 */
export function runnerGitSpawnCount(): number {
  return (activeRunnerBackend ? activeRunnerBackend.spawnCount() : 0) + directGitSpawns;
}
