// Component test harness for soda.
//
// Each `TestRepo` instance owns a fresh tmp repo root and temp HOME. Ordinary
// coverage runs in-process over MemoryPal so contract and scenario tests stay
// hermetic; explicit subprocess cases are treated as separate contracts and fail
// loudly instead of silently switching execution paths.
import path from "node:path";
import os from "node:os";
import { fileURLToPath } from "node:url";
import { JOURNAL_CAPTURE_EXEMPT } from "../../src/journal/captureContract.js";
import { readRecords } from "../../src/journal/log.js";
import { journalDir } from "../../src/journal/paths.js";
import { findRepoRoot, repoWorkspaceDir, isWorkspaceInitialized } from "../../src/workspace/paths.js";
import { runCli } from "../../src/cli/runCli.js";
import { ExitSignal, type PlatformHost } from "../../src/platform/host.js";
import { installRunnerGitBackend, testGitBackend } from "../support/testBackend.js";
import { fs, setHostFs } from "../../src/platform/hostFs.js";
import { createMemFs } from "../support/memfs.js";
import { initializeOrAdopt } from "../../src/workspace/initialize.js";

// Route every filesystem call the product and this harness make through an
// in-memory overlay so per-test sandbox IO never touches real disk. Installed
// before any TestRepo is built. Real artifacts (dist/, node_modules/) still read
// through real node:fs because only mkdtemp sandbox roots are memory-backed.
setHostFs(createMemFs());

// The harness is 100% MemoryPal: every git operation and sd invocation runs
// in-process against the same backend so tests never need a subprocess.
const PAL = "memory" as const;
installRunnerGitBackend(PAL);

/** The PAL this test process runs under. */
export function palMode(): "memory" {
  return PAL;
}

export function supportsSubprocessInterop(): boolean {
  return false;
}

export function supportsRealGitFixtures(): boolean {
  return false;
}

export function supportsSidequestRefreshInterop(): boolean {
  return process.platform !== "win32";
}

// Commands that still need a real subprocess for platform behavior (for example
// live vdiff and update). The harness keeps those explicit so subprocess
// contracts remain deliberate.
const SUBPROCESS_ONLY_COMMANDS = new Set(["vdiff", "update"]);

function requiresSubprocess(command: string | undefined, args: readonly string[]): boolean {
  if (command === "vdiff" && args.includes("--html")) {
    return false;
  }
  return command !== undefined && SUBPROCESS_ONLY_COMMANDS.has(command);
}

function firstCommand(args: readonly string[]): string | undefined {
  return args.find((a) => !a.startsWith("-"));
}

/**
 * Run the CLI in-process and return a host-equivalent RunResult. Command
 * stdout/stderr flow through the host. A handful of deep warning sites still
 * write process.stderr directly without a host; those are captured by briefly
 * intercepting process.stderr only. process.stdout is left untouched so the
 * node:test TAP reporter (which writes to stdout) is never captured. Safe
 * because component test files run their tests serially.
 */
async function inProcessRun(
  cwd: string,
  args: string[],
  home: string,
  env: NodeJS.ProcessEnv,
  cliOverrides: Record<string, unknown> = {},
): Promise<RunResult> {
  const stdoutChunks: string[] = [];
  const stderrChunks: string[] = [];
  let exitCode = 0;
  const host: PlatformHost = {
    out: (s) => {
      stdoutChunks.push(s);
    },
    err: (s) => {
      stderrChunks.push(s);
    },
    setExitCode: (c) => {
      exitCode = c;
    },
    exit: (c) => {
      throw new ExitSignal(c);
    },
    homeDir: () => home,
    exitCode: () => exitCode,
  };
  const origErr = process.stderr.write.bind(process.stderr);
  const stderrIsTtyDescriptor = Object.getOwnPropertyDescriptor(process.stderr, "isTTY");
  const stderrColumnsDescriptor = Object.getOwnPropertyDescriptor(process.stderr, "columns");
  process.stderr.write = ((chunk: string | Uint8Array, enc?: unknown, cb?: unknown): boolean => {
    stderrChunks.push(typeof chunk === "string" ? chunk : Buffer.from(chunk).toString("utf8"));
    const done = typeof enc === "function" ? enc : cb;
    if (typeof done === "function") {
      (done as () => void)();
    }
    return true;
  }) as typeof process.stderr.write;
  Object.defineProperty(process.stderr, "isTTY", { configurable: true, value: false });
  Object.defineProperty(process.stderr, "columns", { configurable: true, value: undefined });
  const keys = new Set(Object.keys(env));
  const previousValues = new Map<string, string | undefined>();
  for (const key of keys) {
    previousValues.set(key, process.env[key]);
  }
  for (const [key, value] of Object.entries(env)) {
    if (value === undefined) {
      delete process.env[key];
    } else {
      process.env[key] = value;
    }
  }
  let status: number;
  try {
    status = await runCli(args, host, { workingDir: cwd, ...cliOverrides } as Parameters<typeof runCli>[2]);
  } catch (err) {
    const msg = err instanceof Error ? `${err.name}: ${err.message}` : String(err);
    stderrChunks.push(`soda: internal error: ${msg}\n`);
    status = 2;
  } finally {
    process.stderr.write = origErr;
    if (stderrIsTtyDescriptor) {
      Object.defineProperty(process.stderr, "isTTY", stderrIsTtyDescriptor);
    } else {
      Reflect.deleteProperty(process.stderr, "isTTY");
    }
    if (stderrColumnsDescriptor) {
      Object.defineProperty(process.stderr, "columns", stderrColumnsDescriptor);
    } else {
      Reflect.deleteProperty(process.stderr, "columns");
    }
    for (const [key, value] of previousValues) {
      if (value === undefined) {
        delete process.env[key];
      } else {
        process.env[key] = value;
      }
    }
  }
  return { status, stdout: stdoutChunks.join(""), stderr: stderrChunks.join("") };
}

const HERE = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(HERE, "..", "..");
const DIST_CLI = path.join(REPO_ROOT, "dist", "cli.js");

// soda is JSON-only: there is no human output format. `runSd` and `runSdRaw`
// are now identical and both exercise the JSON envelope; `runSdRaw` is kept as
// an alias so existing JSON-default tests keep working.

export interface RunResult {
  status: number;
  stdout: string;
  stderr: string;
}

export interface DisabledChildProcess {
  readonly exitCode: number | null;
  readonly signalCode: NodeJS.Signals | null;
  readonly stdout?: { on(event: "data", listener: (chunk: Buffer) => void): void };
  readonly stderr?: { on(event: "data", listener: (chunk: Buffer) => void): void };
  on(event: "close", listener: (code: number | null) => void): void;
  kill(signal?: NodeJS.Signals | number): boolean;
}

export interface RunOptions {
  input?: string;
  extraEnv?: Record<string, string>;
}

export interface CliHarnessOptions extends RunOptions {
  cwd?: string;
  skipJournalContract?: boolean;
  cliOverrides?: Record<string, unknown>;
}

export interface TestRepoOptions {
  branch?: string;
  /** Optional initial files to commit. Each entry is [relpath, content, msg]. */
  seed?: Array<[string, string, string]>;
  /** Git object format for the repo. Defaults to sha1; pass "sha256" for SHA-256 repos. */
  objectFormat?: "sha1" | "sha256";
  /**
   * When true (default) the harness runs `sd init` in-process the first time a
   * non-establishing, non-status command is invoked against an uninitialized
   * repo. This mirrors the product's establishing step so the vast majority of
   * scenarios need no explicit init. Set false to drive an intentionally
   * uninitialized repo (for gate tests).
   */
  autoInit?: boolean;
}

// Commands that create/adopt the workspace, plus status, run before the
// workspace exists, so the harness must never auto-init ahead of them.
const HARNESS_PRE_INIT_COMMANDS = new Set(["init", "clone", "connect", "status"]);

function copyDirectoryContents(src: string, dest: string): void {
  fs.mkdirSync(dest, { recursive: true });
  for (const entry of fs.readdirSync(src, { withFileTypes: true })) {
    const srcPath = path.join(src, entry.name);
    const destPath = path.join(dest, entry.name);
    if (entry.isDirectory()) {
      copyDirectoryContents(srcPath, destPath);
    } else if (entry.isSymbolicLink()) {
      fs.symlinkSync(fs.readlinkSync(srcPath), destPath);
    } else {
      fs.copyFileSync(srcPath, destPath);
    }
  }
}

export class TestRepoSnapshot {
  private readonly snapshotCwdDir: string;
  private readonly snapshotHomeDir: string;

  private constructor(snapshotCwdDir: string, snapshotHomeDir: string) {
    this.snapshotCwdDir = snapshotCwdDir;
    this.snapshotHomeDir = snapshotHomeDir;
  }

  static capture(source: TestRepo): TestRepoSnapshot {
    const snapshotCwdDir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-snapshot-cwd-")));
    const snapshotHomeDir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-snapshot-home-")));
    copyDirectoryContents(source.cwd, snapshotCwdDir);
    copyDirectoryContents(source.home, snapshotHomeDir);
    testGitBackend.cloneRepoState(source.cwd, snapshotCwdDir);
    return new TestRepoSnapshot(snapshotCwdDir, snapshotHomeDir);
  }

  create(): TestRepo {
    const cwd = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-component-cwd-")));
    const home = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-component-home-")));
    copyDirectoryContents(this.snapshotCwdDir, cwd);
    copyDirectoryContents(this.snapshotHomeDir, home);

    const repo = Object.create(TestRepo.prototype) as TestRepo;
    (repo as unknown as { cwd: string; home: string; clSeq: number }).cwd = cwd;
    (repo as unknown as { cwd: string; home: string; clSeq: number }).home = home;
    (repo as unknown as { cwd: string; home: string; clSeq: number }).clSeq = 0;

    testGitBackend.cloneRepoState(this.snapshotCwdDir, cwd);
    return repo;
  }

  destroy(): void {
    rmrf(this.snapshotCwdDir);
    rmrf(this.snapshotHomeDir);
  }
}

/**
 * Owns a temp git repo and a temp HOME for one component scenario. Destroy when
 * the scenario is done to reclaim disk.
 */
export class TestRepo {
  readonly cwd: string;
  readonly home: string;
  private clSeq = 0;
  private readonly autoInit: boolean;
 
  constructor(opts: TestRepoOptions = {}) {
    const branch = opts.branch ?? "main";
    this.autoInit = opts.autoInit !== false;
    const template = ensureTemplate(branch, opts.objectFormat ?? "sha1");
    this.cwd = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-component-cwd-")));
    this.home = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-component-home-")));
    // Copy the pre-initialized template git dir rather than re-running
    // `git init` + 3x `git config` (~500ms saved per test on Windows).
    fs.cpSync(template, this.cwd, { recursive: true });
    if (opts.seed) {
      for (const [rel, content, msg] of opts.seed) {
        this.writeFile(rel, content);
        this.runGit(["add", rel]);
        this.runGit(["commit", "-qm", msg]);
      }
    }
  }

  private env(extra?: Record<string, string>): NodeJS.ProcessEnv {
    return {
      ...process.env,
      HOME: this.home,
      USERPROFILE: this.home,
      LOCALAPPDATA: path.join(this.home, "AppData", "Local"),
      // Force git to ignore the developer's global config so per-user hooks,
      // signing keys, or templateDir do not leak in.
      GIT_CONFIG_GLOBAL: path.join(this.home, ".gitconfig-empty"),
      GIT_CONFIG_SYSTEM: process.platform === "win32" ? "NUL" : "/dev/null",
      ...(extra ?? {}),
    };
  }

  /** Run a git command in the test repo via the in-memory backend. */
  runGit(args: string[], opts: RunOptions = {}): RunResult {
    return this.runGitIn(this.cwd, args, opts);
  }

  /** Run a git command in an arbitrary worktree owned by this test repo. */
  runGitIn(cwd: string, args: string[], opts: RunOptions = {}): RunResult {
    const stdin = opts.input !== undefined ? Buffer.from(opts.input, "utf8") : undefined;
    const r = testGitBackend.run(args, { cwd, stdin });
    return { status: r.status, stdout: r.stdout.toString("utf8"), stderr: r.stderr };
  }

  /** Run the built sd binary in the test repo IN-PROCESS (JSON-only). */
  async runSd(args: string[], opts: RunOptions = {}): Promise<RunResult> {
    return this.runInProcIn(this.cwd, args, opts);
  }

  /** Run the CLI in-process with optional test-only overrides and journal-contract bypass. */
  async runCliHarness(args: string[], opts: CliHarnessOptions = {}): Promise<RunResult> {
    const cwd = opts.cwd ?? this.cwd;
    await this.ensureAutoInit(cwd, firstCommand(args));
    const result = await inProcessRun(cwd, args, this.home, this.env(opts.extraEnv), opts.cliOverrides ?? {});
    if (!opts.skipJournalContract) {
      this.assertJournalContract(args, result, cwd);
    }
    return result;
  }

  /**
   * Alias of `runSd`. soda is JSON-only, so there is no text-injection variant
   * anymore; both run the CLI and get the JSON envelope.
   */
  async runSdRaw(args: string[], opts: RunOptions = {}): Promise<RunResult> {
    return this.runInProcIn(this.cwd, args, opts);
  }

  /**
   * Run the built sd binary with a custom working directory. Used to drive sd
   * from inside a linked worktree (e.g. a sandbox dir created outside this.cwd)
   * while still sharing this repo's sandboxed HOME and git config.
   */
  async runSdIn(cwd: string, args: string[], opts: RunOptions = {}): Promise<RunResult> {
    return this.runInProcIn(cwd, args, opts);
  }

  /**
   * Run the built sd binary IN-PROCESS via runCli for `cwd`. Commands that still
   * need a subprocess fail loudly so tests detect unsupported behavior instead
   * of silently switching to a different execution path.
   */
  private async runInProcIn(cwd: string, args: string[], opts: RunOptions = {}): Promise<RunResult> {
    const command = firstCommand(args);
    if (requiresSubprocess(command, args) || opts.input !== undefined || opts.extraEnv !== undefined) {
      throw new Error(`the no-subprocess component harness cannot run '${command ?? "<none>"}' via a subprocess`);
    }

    await this.ensureAutoInit(cwd, command);
    const result = await inProcessRun(cwd, args, this.home, this.env(opts.extraEnv));
    this.assertJournalContract(args, result, cwd);
    return result;
  }

  /**
   * Establish the soda workspace once, in-process, before the first ordinary
   * command runs against an uninitialized repo. This replaces the old lazy
   * bootstrap that buildContext used to perform: the product now gates
   * uninitialized repos, so scenarios that expect a working repo must be
   * established first. Calls initializeOrAdopt directly against the shared
   * in-memory git backend, so it mints identity + meta + git interlock exactly
   * as the real establishing verbs do, with no journal records written.
   */
  private async ensureAutoInit(cwd: string, command: string | undefined): Promise<void> {
    if (!this.autoInit) {
      return;
    }
    if (command !== undefined && HARNESS_PRE_INIT_COMMANDS.has(command)) {
      return;
    }
    let repoRoot: string;
    try {
      repoRoot = findRepoRoot(cwd);
    } catch {
      return;
    }
    if (isWorkspaceInitialized(repoRoot)) {
      return;
    }
    await initializeOrAdopt(repoRoot);
  }

  writeFile(rel: string, content: string): void {
    const full = path.join(this.cwd, rel);
    fs.mkdirSync(path.dirname(full), { recursive: true });
    fs.writeFileSync(full, content);
  }
 
  /** Binary writer for round-trip and NUL-byte tests. */
  writeBytes(rel: string, bytes: Buffer): void {
    const full = path.join(this.cwd, rel);
    fs.mkdirSync(path.dirname(full), { recursive: true });
    fs.writeFileSync(full, bytes);
  }

  readFile(rel: string): string {
    return fs.readFileSync(path.join(this.cwd, rel), "utf8");
  }

  readBytes(rel: string): Buffer {
    return fs.readFileSync(path.join(this.cwd, rel));
  }

  exists(rel: string): boolean {
    return fs.existsSync(path.join(this.cwd, rel));
  }

  /**
   * Open file(s) the new way. soda has no mark-for-edit verbs: a path is
   * "opened" only when it actually differs from HEAD, and auto-discovery
   * sinks that drift into the default changelist on the next command. This
   * helper makes a real working-tree change so auto-discovery has something
   * to find, then moves the file(s) to a named CL with `assign` when a
   * non-default `cl` is requested.
   *
   * `action` mirrors the removed sd verbs for test readability:
   *   - "edit"   rewrites an existing tracked file (default body `${rel} edited\n`)
   *   - "add"    creates a new file (default body `${rel}\n`)
   *   - "delete" removes the file from the working tree
   *
   * Pass `content` to pin the exact body for edit/add; content-asserting
   * tests must use it. Returns the forcing command's result so callers can
   * still assert status/stderr.
   */
  async open(
    action: "edit" | "add" | "delete",
    rels: string[],
    opts: { cl?: string; content?: string } = {},
  ): Promise<RunResult> {
    for (const rel of rels) {
      if (action === "delete") {
        fs.rmSync(path.join(this.cwd, rel), { force: true });
      } else {
        const body = opts.content ?? (action === "add" ? `${rel}\n` : `${rel} edited\n`);
        this.writeFile(rel, body);
      }
    }
    if (opts.cl && opts.cl !== "default") {
      return this.runSd(["assign", "-c", opts.cl, ...rels]);
    }
    // Use a mutating command so auto-discovery persists the default entry.
    return this.runSd(["assign", "-c", "default", ...rels]);
  }

  /** Helper: stage + commit a file via git directly (simulates external git). */
  externalCommit(rel: string, content: string, msg: string): string {
    this.writeFile(rel, content);
    this.runGit(["add", rel]);
    this.runGit(["commit", "-qm", msg]);
    return this.runGit(["rev-parse", "HEAD"]).stdout.trim();
  }

  /** Set a key in the test repo's local git config. */
  setGitConfig(key: string, value: string): void {
    this.runGit(["config", "--local", key, value]);
  }

  /** Append a line to .gitignore, creating it if absent. */
  appendGitignore(line: string): void {
    const full = path.join(this.cwd, ".gitignore");
    const cur = fs.existsSync(full) ? fs.readFileSync(full, "utf8") : "";
    fs.writeFileSync(full, cur + (cur.endsWith("\n") || cur === "" ? "" : "\n") + line + "\n");
  }

  /**
   * Create a symbolic link inside the test repo. Throws if the platform
   * doesn't allow it (Windows requires admin/developer mode for non-junctions).
   * Tests that need this should gate on `canSymlink(this)`.
   */
  mkSymlink(linkRel: string, targetRel: string): void {
    const linkAbs = path.join(this.cwd, linkRel);
    fs.mkdirSync(path.dirname(linkAbs), { recursive: true });
    fs.symlinkSync(targetRel, linkAbs);
  }

  /**
   * Create a fresh named pending changelist via `sd change <name>` and return
   * its name. The `desc` label is slugified into a valid CL token and a
   * per-repo sequence suffix guarantees a unique name across calls. Replaces
   * the old `sd change -i` form pathway now that pending CLs carry no
   * description until submit; the name is the CL's identity.
   */
  async newCl(desc = "test"): Promise<string> {
    const slug = desc.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-+|-+$/g, "") || "cl";
    const name = `${slug}-${++this.clSeq}`;
    const out = await this.runSd(["change", name]);
    if (out.status !== 0) {
      throw new Error(`sd change ${name} failed: ${out.stderr || out.stdout}`);
    }
    return name;
  }

  /** Absolute path inside the test repo. */
  abs(rel: string): string {
    return path.join(this.cwd, rel);
  }

  /**
   * Return the on-disk path to soda's workspace dir for THIS repo: `<repo>/.sd`,
   * a sibling of `.git`. Assumes the built sd CLI has run at least once so the
   * layout exists.
   */
  workspaceRepoDir(): string {
    const dir = path.join(this.cwd, ".sd");
    if (!fs.existsSync(dir)) {
      throw new Error(`workspace layout not yet created at ${dir}; run an sd command first`);
    }
    return dir;
  }

  /** Path of the worktree subdir; assumes the default single-worktree. */
  workspaceWorktreeDir(): string {
    const wts = path.join(this.workspaceRepoDir(), "worktrees");
    const entries = fs.readdirSync(wts);
    if (entries.length !== 1) {
      throw new Error(`expected exactly one workspace worktree dir, found ${entries.length}`);
    }
    return path.join(wts, entries[0]);
  }

  workspacePendingPath(): string {
    return path.join(this.workspaceWorktreeDir(), "pending.json");
  }

  workspaceStatePath(): string {
    return path.join(this.workspaceWorktreeDir(), "state.json");
  }

  /**
   * Read pending.json directly (bypasses locks). For inspection only.
   */
  readPending(): { version: 1; changelists: Record<string, { description: string; files: Array<{ workspacePath: string; depotPath: string; action: string; type: string; haveRev: string; openedAt: string }>; createdAt: string; updatedAt: string }>; chunkOwnership?: Record<string, unknown[]> } {
    return JSON.parse(fs.readFileSync(this.workspacePendingPath(), "utf8"));
  }

  /**
   * Overwrite pending.json directly. For workspace-corruption + bookkeeping tests.
   * Bypasses sd's locks — only call when no sd process is running.
   */
  writePendingRaw(content: string): void {
    fs.writeFileSync(this.workspacePendingPath(), content);
  }

  /** Overwrite state.json directly. */
  writeStateRaw(content: string): void {
    fs.writeFileSync(this.workspaceStatePath(), content);
  }

  /**
   * Run the built CLI without blocking. The no-subprocess harness executes
   * supported commands in-process, so this helper simply reuses runSd.
   */
  runSdAsync(args: string[], opts: RunOptions = {}): Promise<RunResult> {
    return this.runSd(args, opts);
  }

  spawnSdRaw(_args: string[]): DisabledChildProcess {
    throw new Error(
      "spawnSdRaw is disabled in the no-subprocess test harness; subprocess-only interop tests must run through production routing",
    );
  }

  private assertJournalContract(args: readonly string[], result: RunResult, cwd: string): void {
    const command = args.find((arg) => !arg.startsWith("-"));
    if (command === undefined || JOURNAL_CAPTURE_EXEMPT.has(command) || result.status !== 0) {
      return;
    }

    // Help and usage screens are text-exempt for every command and never route
    // through runCommand, so they legitimately produce no journal record.
    for (const arg of args) {
      if (arg === "--") {
        break;
      }
      if (arg === "help" || arg === "--help" || arg === "-h") {
        return;
      }
    }

    // Resolve the journal dir the way the product does, not as `cwd/.sd`: a
    // command run inside a linked worktree (a sidequest) records into the SHARED
    // main-repo `.sd`, and a global verb run outside any repo records into the
    // profile `~/.sd`. Check every dir a successful command could have written.
    const candidateDirs = new Set<string>([path.join(this.home, ".sd", "journal")]);
    try {
      candidateDirs.add(journalDir(repoWorkspaceDir(findRepoRoot(cwd))));
    } catch {
      // cwd is not inside a repo; the home profile dir above already covers it.
    }
    const records = [...candidateDirs].flatMap((dir) => readRecords(dir, 20));
    const captured = records.some((record) => record.type === "begin" && record.command === command);
    if (!captured) {
      throw new Error(
        `journal contract violation: command '${command}' ran successfully but produced no journal record and is not in JOURNAL_CAPTURE_EXEMPT (src/journal/captureContract.ts). Route it through runCommand/runMutatingCommand, or add an explicit exemption with a reason.`,
      );
    }
  }

  journalSinkDir(): string {
    const candidateDirs = [path.join(this.home, ".sd", "journal")];
    try {
      candidateDirs.push(journalDir(repoWorkspaceDir(findRepoRoot(this.cwd))));
    } catch {
      // cwd is not inside a repo; the home profile dir above already covers it.
    }
    return candidateDirs.find((dir) => fs.existsSync(dir)) ?? candidateDirs[0];
  }

  destroy(): void {
    rmrf(this.cwd);
    rmrf(this.home);
  }
}

/**
 * Lazily build a template git dir per branch name. The template is initialized
 * with an in-memory git config and a minimal `.git` layout, and copied into each
 * fresh repo so tests bootstrap repo state in-process.
 *
 * The template dir is cleaned up at process exit.
 */
const templateCache = new Map<string, string>();
let templateCleanupRegistered = false;

function ensureTemplate(branch: string, objectFormat: "sha1" | "sha256" = "sha1"): string {
  const key = `${branch}:${objectFormat}`;
  const cached = templateCache.get(key);
  if (cached) {
    return cached;
  }
  const dir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), `soda-tpl-${branch}-${objectFormat}-`)));
  fs.mkdirSync(path.join(dir, ".git"), { recursive: true });
  const cfgPath = path.join(dir, ".git", "config");
  fs.writeFileSync(cfgPath, `[extensions]\n\tobjectformat = ${objectFormat}\n[core]\n\tautocrlf = false\n`);
  fs.writeFileSync(path.join(dir, ".git", "HEAD"), `ref: refs/heads/${branch}\n`);
  templateCache.set(key, dir);
  if (!templateCleanupRegistered) {
    templateCleanupRegistered = true;
    process.once("exit", () => {
      for (const d of templateCache.values()) {
        try {
          fs.rmSync(d, { recursive: true, force: true });
        } catch {
          // best-effort
        }
      }
    });
  }
  return dir;
}

/**
 * Returns true when the current platform allows creating symlinks without
 * elevated privileges. Used to gate symlink-rejection tests on Windows where
 * `fs.symlinkSync` may fail with EPERM in non-developer-mode shells.
 */
export function canSymlink(repo: TestRepo): boolean {
  const probe = path.join(repo.cwd, `.soda-symlink-probe-${process.pid}`);
  const target = path.join(repo.cwd, "soda-symlink-probe-target");
  try {
    fs.writeFileSync(target, "x");
    fs.symlinkSync(target, probe);
    fs.unlinkSync(probe);
    fs.unlinkSync(target);
    return true;
  } catch {
    try {
      fs.unlinkSync(target);
    } catch {
      // ignore
    }
    return false;
  }
}

function rmrf(p: string): void {
  try {
    fs.rmSync(p, { recursive: true, force: true });
  } catch {
    // best effort
  }
}

/**
 * Convenience: build a repo, run a scenario function, always destroy.
 */
export function withRepo<T>(opts: TestRepoOptions, fn: (r: TestRepo) => T): T {
  const r = new TestRepo(opts);
  try {
    return fn(r);
  } finally {
    r.destroy();
  }
}

/**
 * Did the built sd CLI artifact exist? Use to short-circuit a whole suite when
 * the build artifact is missing instead of throwing in every scenario.
 */
export function distAvailable(): boolean {
  return fs.existsSync(DIST_CLI);
}

/**
 * Normalizer for golden snapshot comparisons. Replaces sources of
 * environmental variation with stable placeholders so a captured stdout can
 * be diffed across machines.
 */
export interface NormalizeContext {
  cwd: string;
  home?: string;
  user?: string;
  host?: string;
}

export function normalize(s: string, ctx: NormalizeContext): string {
  let out = s;
  // Replace HOME and CWD in raw, forward-slash, and JSON-escaped backslash
  // forms so JSON-encoded paths in any JSON output also get caught.
  for (const [needle, token] of [
    ...(ctx.home ? [[ctx.home, "<HOME>"] as const] : []),
    [ctx.cwd, "<CWD>"] as const,
  ]) {
    out = replaceAll(out, needle, token);
    out = replaceAll(out, needle.replace(/\\/g, "/"), token);
    out = replaceAll(out, needle.replace(/\\/g, "\\\\"), token);
  }
  out = out.replace(/<CWD>([\\/][^\s"']*)/g, (_m, rest: string) => "<CWD>" + rest.replace(/\\/g, "/").replace(/\/+/g, "/"));
  out = out.replace(/<HOME>([\\/][^\s"']*)/g, (_m, rest: string) => "<HOME>" + rest.replace(/\\/g, "/").replace(/\/+/g, "/"));
  // Per-user / per-host identity fields in command output (e.g. changes, pack),
  // both text and JSON forms.
  const user = ctx.user ?? os.userInfo().username;
  const host = ctx.host ?? os.hostname();
  if (user) {
    out = replaceAll(out, `"user":"${user}"`, '"user":"<USER>"');
    out = out.replace(/^(User:)\s+.+$/m, "$1 <USER>");
  }
  if (host) {
    out = replaceAll(out, `"host":"${host}"`, '"host":"<HOST>"');
    out = out.replace(/^(Host:)\s+.+$/m, "$1 <HOST>");
  }
  out = out.replace(/^(Server date:)\s+.+$/m, "$1 <TS>");
  out = out.replace(/"serverDate":"[^"]+"/g, '"serverDate":"<TS>"');
  // timingMs is the per-command execution time stamped on every JSON envelope.
  // It is non-deterministic, so scrub it to a stable token before comparison.
  out = out.replace(/"timingMs":\d+/g, '"timingMs":<MS>');
  // `sd schema` stamps the package version; it is stable within a release but
  // changes every bump, so pin it to keep the catalog goldens release-proof.
  out = out.replace(/"cliVersion":"\d+\.\d+\.\d+[^"]*"/g, '"cliVersion":"<VER>"');
  // `sd doctor` reports the running Node version, which varies by machine.
  // Scrub only the version that follows the literal "Node " label.
  out = out.replace(/Node \d+\.\d+\.\d+/g, "Node <VER>");
  // sd status freshness tokens are sha256 digests of volatile repo state. Scrub
  // them so a status snapshot can be compared across machines and runs.
  out = out.replace(/"(snapshotToken|gitStateToken|sodaStateToken)":"[0-9a-f]+"/g, '"$1":"<TOKEN>"');
  // CL prefixes derived from first-commit sha; normalize <hex>.<seq> after
  // Change/change keywords.
  out = out.replace(/\b([Cc]hange\s+)[0-9a-f]{4,12}(\.\d+)/g, "$1<CL>$2");
  // Auto-minted changelist ids are "<4-hex-of-first-commit>.<seq>" (see
  // workspace/counter.ts + clonePrefixFor). The 4-hex prefix is too short for
  // the generic SHA scrubs below, so pin any quoted CL-id value (e.g. the new
  // CL that `sd revert <change>` / `sd apply` create) to a stable token.
  out = out.replace(/"[0-9a-f]{4}\.\d+"/g, '"<CL>"');
  // Generic SHA placeholders.
  out = out.replace(/\b[0-9a-f]{8}-[0-9a-f]{4}-[1-5][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}\b/gi, "<UUID>");
  out = out.replace(/\b[0-9a-f]{40}\b/g, "<SHA40>");
  out = out.replace(/\b[0-9a-f]{12}\b/g, "<SHA12>");
  out = out.replace(/\b[0-9a-f]{7,11}\b/g, "<SHA>");
  // ISO 8601 and SD-style timestamps.
  out = out.replace(/\b\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?(?:Z|[+-]\d{2}:?\d{2})?\b/g, "<TS>");
  out = out.replace(/\b\d{4}\/\d{2}\/\d{2} \d{2}:\d{2}:\d{2}\b/g, "<TS>");
  // JS Date.toString() form.
  out = out.replace(
    /(?:Sun|Mon|Tue|Wed|Thu|Fri|Sat) \w{3} \d{2} \d{4} \d{2}:\d{2}:\d{2} GMT[+-]\d{4}(?: \([^)]+\))?/g,
    "<TS>",
  );
  // git log default date form.
  out = out.replace(
    /(?:Sun|Mon|Tue|Wed|Thu|Fri|Sat) \w{3} +\d{1,2} \d{2}:\d{2}:\d{2} \d{4} [+-]\d{4}/g,
    "<TS>",
  );
  out = out.replace(/\r\n/g, "\n");
  return out;
}

function replaceAll(s: string, from: string, to: string): string {
  if (from === "") {
    return s;
  }
  return s.split(from).join(to);
}
