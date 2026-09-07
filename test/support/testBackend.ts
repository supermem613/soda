import type { CommandResult, GitBackend, ProcResult, ProcRunOpts, SetupTool, WindowLaunch } from "../../src/platform/proc.js";
import { realRunCheck, setGitBackend } from "../../src/platform/proc.js";
import { RealGitBackend } from "../../src/platform/realGitBackend.js";
import { cpSync } from "node:fs";
import { isMainThread, parentPort, Worker, workerData } from "node:worker_threads";
import { MemGitBackend } from "./memorypal/backend.js";
import { currentFixtureBuilder, recordGitCall, resetContractCoverage } from "./contractCoverage.js";
import { isRuntimeFunction } from "../../src/domain/runtime-type.js";
import { pal as gitPal } from "../../src/git/pal.js";

export type TestPal = "memory" | "production";

type RecordedCall = string[];

interface RunnerBackendExtras {
  drainCalls(): string[][];
  rejectNextPushes(remoteRoot: string, branch: string, count: number): void;
  cloneRepoState(fromRoot: string, toRoot: string): void;
}

interface UpdateRefWorkerData {
  kind: "update-ref-cas";
  repo: string;
  ref: string;
  newTip: string;
  oldTip: string;
}

interface UpdateRefWorkerReady {
  ready: true;
}

export interface UpdateRefWorkerResult {
  ok: boolean;
  error?: string;
}

type UpdateRefWorkerMessage = UpdateRefWorkerReady | UpdateRefWorkerResult;

class RecordingGitBackend implements GitBackend {
  private readonly calls: RecordedCall[] = [];
  private readonly inner: GitBackend;
  private readonly timed: boolean;
  private readonly innerRecordsCalls: boolean;
  private spawns = 0;
  private ms = 0;
  private readonly verbs = new Map<string, { ms: number; count: number }>();

  /**
   * Timing is production-PAL only. A real git call costs 100-460ms, so a pair of
   * performance.now() reads is free against it. MemGitBackend calls are orders
   * of magnitude cheaper and far more numerous, and instrumenting the lane we
   * are trying to keep fast is not worth microsecond attribution on a fake git.
   *
   * Keep constructor params erasable for Node strip-only. Nested source runners
   * may load this file without tsx (CI Node 22 hit parameter-property syntax).
   */
  constructor(inner: GitBackend, timed: boolean) {
    this.inner = inner;
    this.timed = timed;
    const candidate = /* SAFETY: asserted as GitBackend & Partial<RunnerBackendExtras>. */ inner as GitBackend & Partial<RunnerBackendExtras>;
    this.innerRecordsCalls = isRuntimeFunction(candidate.drainCalls);
  }

  run(args: string[], opts: ProcRunOpts): ProcResult {
    this.record(args);
    if (!this.timed) {
      const result = this.inner.run(args, opts);
      // Builder-owned setup may record on memory so unit tests can assert
      // attribution without real git. Non-builder memory calls stay uncovered.
      if (currentFixtureBuilder()) {
        this.cover(args, opts, result, 0);
      }
      return result;
    }
    const started = performance.now();
    let result: ProcResult | undefined;
    try {
      result = this.inner.run(args, opts);
      return result;
    } finally {
      const elapsed = performance.now() - started;
      this.charge(args, elapsed);
      this.cover(args, opts, result, elapsed);
    }
  }

  async runAsync(args: string[], opts: ProcRunOpts): Promise<ProcResult> {
    this.record(args);
    if (!this.timed) {
      const result = this.inner.runAsync ? await this.inner.runAsync(args, opts) : this.inner.run(args, opts);
      if (currentFixtureBuilder()) {
        this.cover(args, opts, result, 0);
      }
      return result;
    }
    const started = performance.now();
    let result: ProcResult | undefined;
    try {
      result = this.inner.runAsync ? await this.inner.runAsync(args, opts) : this.inner.run(args, opts);
      return result;
    } finally {
      const elapsed = performance.now() - started;
      this.charge(args, elapsed);
      this.cover(args, opts, result, elapsed);
    }
  }

  runUserGit(args: string[], opts: ProcRunOpts): ProcResult {
    if (!this.inner.runUserGit) {
      throw new Error("runner backend does not support user git");
    }
    this.record(["user-git", ...args]);
    if (!this.timed) {
      const result = this.inner.runUserGit(args, opts);
      if (currentFixtureBuilder()) {
        this.cover(["user-git", ...args], opts, result, 0);
      }
      return result;
    }
    const started = performance.now();
    let result: ProcResult | undefined;
    try {
      result = this.inner.runUserGit(args, opts);
      return result;
    } finally {
      const elapsed = performance.now() - started;
      this.charge(["user-git", ...args], elapsed);
      this.cover(["user-git", ...args], opts, result, elapsed);
    }
  }

  readHead(repoRoot: string): { sha: string | null; ref: string | null } {
    return this.inner.readHead(repoRoot);
  }

  /**
   * Forward ownership only when the inner backend truly owns the repo.
   * Default false: RealGit has no hasRepo, and a true default blocked the
   * production fs fast path for rev-parse/HEAD (see git/plumbing revParse).
   */
  hasRepo(repoRoot: string): boolean {
    return this.inner.hasRepo?.(repoRoot) ?? false;
  }

  init(repoRoot: string, opts: ProcRunOpts): CommandResult {
    this.record(["init", repoRoot]);
    const result = this.inner.init ? this.inner.init(repoRoot, opts) : this.commandResult(this.inner.run(["init"], { ...opts, cwd: repoRoot }));
    if (this.timed || currentFixtureBuilder()) {
      this.coverCommand(["init"], repoRoot, result);
    }
    return result;
  }

  clone(repoUrl: string, targetPath: string, opts: ProcRunOpts): CommandResult {
    this.record(["clone", repoUrl, targetPath]);
    const result = this.inner.clone ? this.inner.clone(repoUrl, targetPath, opts) : this.commandResult(this.inner.run(["clone", repoUrl, targetPath], opts));
    if (this.timed) {
      this.coverCommand(["clone", repoUrl, targetPath], targetPath, result);
    }
    return result;
  }

  connect(repoUrl: string, repoRoot: string, opts: ProcRunOpts): CommandResult {
    this.record(["remote", "connect", repoUrl, repoRoot]);
    const result = this.inner.connect
      ? this.inner.connect(repoUrl, repoRoot, opts)
      : this.commandResult(this.inner.run(["remote", "add", "origin", repoUrl], { ...opts, cwd: repoRoot }));
    if (this.timed) {
      this.coverCommand(["remote", "add", "origin", repoUrl], repoRoot, result);
    }
    return result;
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
    const candidate = /* SAFETY: asserted as GitBackend & Partial<RunnerBackendExtras>. */ this.inner as GitBackend & Partial<RunnerBackendExtras>;
    const innerCalls = isRuntimeFunction(candidate.drainCalls)
      ? candidate.drainCalls()
      : [];
    const calls = [...this.calls, ...innerCalls.map((args) => [...args])];
    this.calls.length = 0;
    return calls;
  }

  rejectNextPushes(remoteRoot: string, branch: string, count: number): void {
    const reject = (/* SAFETY: asserted as GitBackend & Partial<RunnerBackendExtras>. */ this.inner as GitBackend & Partial<RunnerBackendExtras>).rejectNextPushes;
    if (!reject) {
      throw new Error("runner backend does not support forced push rejections");
    }
    reject.call(this.inner, remoteRoot, branch, count);
  }

  cloneRepoState(fromRoot: string, toRoot: string): void {
    const cloneRepoState = (/* SAFETY: asserted as GitBackend & Partial<RunnerBackendExtras>. */ this.inner as GitBackend & Partial<RunnerBackendExtras>).cloneRepoState;
    if (cloneRepoState) {
      cloneRepoState.call(this.inner, fromRoot, toRoot);
      return;
    }
    // The in-memory backend can clone its own simulated repo state, but a real repository on disk has no such shortcut, so copying the directory makes a canonical fixture reusable without rebuilding it with real git.
    cpSync(fromRoot, toRoot, { recursive: true });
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
   * Attribute elapsed time to the git verb.
   *
   * `-c` takes its setting as a SEPARATE argv element, so a naive "first token
   * without a dash" scan charges soda's trusted calls to `core.hooksPath=...`
   * or `user.name=...` rather than to checkout or worktree, and fragments one
   * verb into machine-dependent buckets. This mirrors gitVerb in
   * src/platform/proc.ts, which is the same rule applied to the same argv.
   */
  private charge(args: string[], elapsed: number): void {
    this.ms += elapsed;
    let verb = "unknown";
    for (let i = 0; i < args.length; i += 1) {
      const token = args[i];
      if (token === "-c") {
        i += 1;
        continue;
      }
      if (token.startsWith("-")) {
        continue;
      }
      verb = token;
      break;
    }
    const slot = this.verbs.get(verb) ?? { ms: 0, count: 0 };
    slot.ms += elapsed;
    slot.count += 1;
    this.verbs.set(verb, slot);
  }

  /**
   * Record the (input, output, command) triple for this call.
   *
   * Always on for production PAL (timed). On memory PAL only when a fixture
   * builder owns the call, so attribution unit tests do not need real git and
   * ordinary MemoryPal traffic stays unhashed.
   */
  private cover(args: string[], opts: ProcRunOpts | undefined, result: ProcResult | undefined, elapsed: number): void {
    recordGitCall({
      argv: args,
      cwd: opts?.cwd,
      status: result ? result.status : -1,
      stdout: result?.stdout,
      stderr: result?.stderr,
      ms: elapsed,
      origin: "backend",
    });
  }

  /** Same triple, for the paths that return a CommandResult instead of a ProcResult. */
  private coverCommand(args: string[], cwd: string, result: CommandResult): void {
    recordGitCall({
      argv: args,
      cwd,
      status: result.status,
      stdout: result.stdout,
      stderr: result.stderr,
      origin: "backend",
    });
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

  /**
   * Wall time spent inside git for this file, which the spawn count cannot show.
   *
   * A budget denominated in process COUNT permits an unbounded cost blowup
   * inside any single process: this lane once had checkout calls averaging ten
   * seconds while the budget, which prices a spawn at roughly 90ms, reported no
   * change at all. Counts stay the gate because they are exact; this is the
   * companion number that makes a cost question answerable without bespoke
   * instrumentation.
   */
  spawnMs(): number {
    return this.ms;
  }

  verbBreakdown(): Array<{ verb: string; ms: number; count: number }> {
    return [...this.verbs.entries()]
      .map(([verb, slot]) => ({ verb, ms: Math.round(slot.ms), count: slot.count }))
      .sort((a, b) => b.ms - a.ms);
  }
}

let activeRunnerBackend: RecordingGitBackend | null = null;
let activeRunnerPal: TestPal | null = null;
let directGitSpawns = 0;
let directGitMs = 0;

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

function waitForWorkerMessage(worker: Worker): Promise<UpdateRefWorkerMessage> {
  return new Promise((resolve, reject) => {
    worker.once("message", (message: UpdateRefWorkerMessage) => resolve(message));
    worker.once("error", reject);
  });
}

export async function startRefCasWorker(
  repo: string,
  newTip: string,
  oldTip: string,
): Promise<{ release(): void; result: Promise<UpdateRefWorkerResult> }> {
  const worker = new Worker(new URL(import.meta.url), {
    workerData: {
      kind: "update-ref-cas",
      repo,
      ref: "refs/heads/main",
      newTip,
      oldTip,
    } satisfies UpdateRefWorkerData,
  });
  const ready = await waitForWorkerMessage(worker);
  if (!("ready" in ready)) {
    throw new Error(`update-ref CAS worker failed before ready: ${ready.error ?? "unknown error"}`);
  }
  const result = waitForWorkerMessage(worker).then((message) => {
    if (!("ok" in message)) {
      throw new Error("update-ref CAS worker emitted ready twice");
    }
    return message;
  });
  return {
    release: () => worker.postMessage({ go: true }),
    result,
  };
}

export function installRunnerGitBackend(pal: TestPal): GitBackend {
  let backend: GitBackend;
  if (pal === "production") {
    backend = new RealGitBackend();
  } else if (pal === "memory") {
    backend = new MemGitBackend();
  } else {
    throw new Error(`invalid test PAL: ${String(pal)}`);
  }
  activeRunnerBackend = new RecordingGitBackend(backend, pal === "production");
  activeRunnerPal = pal;
  directGitSpawns = 0;
  directGitMs = 0;
  resetContractCoverage();
  setGitBackend(activeRunnerBackend);
  return activeRunnerBackend;
}

export function installStubGitBackend(backend: GitBackend): void {
  setGitBackend(backend);
}

export function currentTestPal(): TestPal {
  if (!activeRunnerPal) {
    throw new Error("runner git backend has not been installed");
  }
  return activeRunnerPal;
}

if (!isMainThread) {
  const data = /* SAFETY: this module creates workers with UpdateRefWorkerData. */ workerData as UpdateRefWorkerData;
  if (data.kind === "update-ref-cas") {
    if (!parentPort) {
      throw new Error("update-ref CAS worker requires a parent port");
    }
    const workerParentPort = parentPort;
    setGitBackend(new RealGitBackend());
    workerParentPort.postMessage({ ready: true } satisfies UpdateRefWorkerReady);
    workerParentPort.once("message", () => {
      try {
        gitPal.refs.updateRefCas(data.ref, data.newTip, data.oldTip, data.repo);
        workerParentPort.postMessage({ ok: true } satisfies UpdateRefWorkerResult);
      } catch (error) {
        workerParentPort.postMessage({
          ok: false,
          error: error instanceof Error ? error.message : String(error),
        } satisfies UpdateRefWorkerResult);
      } finally {
        workerParentPort.close();
      }
    });
  }
}

/**
 * Record a git process a fixture started itself, outside soda's backend.
 *
 * Fixture setup spawns real git without going through the installed backend, so
 * it was invisible to the budget even though every one of those calls is a real
 * process costing the same ~90ms. Counting it here keeps the budget honest about
 * total contract process cost: a card that drives no sd lifecycle can still be
 * expensive, and hiding that cost made "0 spawns" claims misleading.
 *
 * `detail` is optional only so existing callers keep compiling. Omitting it
 * costs the call its coverage key, which means the uniqueness guard cannot see
 * it: every fixture that spawns git MUST pass it.
 */
export function recordDirectGitSpawn(
  elapsedMs = 0,
  detail?: { argv: readonly string[]; cwd?: string; status?: number; stdout?: string | Buffer; stderr?: string | Buffer },
): void {
  directGitSpawns += 1;
  directGitMs += elapsedMs;
  if (detail) {
    recordGitCall({
      argv: detail.argv,
      cwd: detail.cwd,
      status: detail.status ?? 0,
      stdout: detail.stdout,
      stderr: detail.stderr,
      ms: elapsedMs,
      origin: "direct",
    });
  }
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

/**
 * Wall time inside git for this file, production PAL only; 0 on MemoryPal.
 *
 * Reported alongside the spawn count so the ledger can rank removal work by what
 * a contract actually costs. It is advisory and must never become a gate: the
 * same file measures 36s alone and 100s under suite contention, so a threshold
 * on it would be pure flake.
 */
export function runnerGitMs(): number {
  return Math.round((activeRunnerBackend ? activeRunnerBackend.spawnMs() : 0) + directGitMs);
}

/** Per-verb git cost for this file, slowest first. Production PAL only. */
export function runnerGitVerbs(): Array<{ verb: string; ms: number; count: number }> {
  return activeRunnerBackend ? activeRunnerBackend.verbBreakdown() : [];
}

export { contractCoverageRecords, withFixtureBuilder, withFixtureBuilderAsync, recordWorktreeMutation } from "./contractCoverage.js";
