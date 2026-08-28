import { execFileSync, spawn, spawnSync } from "node:child_process";
import fs from "node:fs";
import fsp from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

// Fixture trees here reach tens of thousands of files, where per-file cost is
// syscall latency rather than CPU. Measured 20,000-file writes were 15,351 ms
// at 8, 12,944 ms at 16, and 11,125 ms at 32; 32 is the measured fastest value.
const FIXTURE_IO_CONCURRENCY = 32;

// Kept in sync with opened-streaming-flatcost marks so prepare-tests can warm
// the shared tiered fixture before the suite pays a cold high-mark file write.
export const OPENED_FLATCOST_LOW_MARK = 2_000;
export const OPENED_FLATCOST_HIGH_MARK = 10_000;

async function forEachPooled<T>(items: readonly T[], worker: (item: T) => Promise<void>): Promise<void> {
  let next = 0;
  const runners = Array.from({ length: Math.min(FIXTURE_IO_CONCURRENCY, items.length) }, async () => {
    while (true) {
      const index = next;
      next += 1;
      if (index >= items.length) {
        return;
      }
      await worker(items[index]!);
    }
  });
  await Promise.all(runners);
}

export interface RunStatusResult {
  status: number;
  stdout: string;
  stderr: string;
  stdoutBytes: number;
}

export interface RunStatusOptions {
  heapMb: number;
  args?: string[];
  collectOutput?: boolean;
}

type AttachUntrackedTieredFixtureResultContract = {
    highRel: string;
    lowRel: string;
  };
export class ChildCliHarness {
  readonly repoRoot: string;
  worktreeRoot = "";
  home = "";
  // Each harness bundles into its own directory. scripts/bundle.mjs wipes its
  // output directory first, so two harnesses sharing one would delete a CLI the
  // other is executing. The directory must stay inside the repo because the
  // bundled CLI locates its install root by walking up from its own location.
  bundleDir = "";
  env: NodeJS.ProcessEnv = {};
  // Junction/symlink fixture roots must be unlinked before recursive teardown.
  // readdir({recursive}) follows them and would delete the shared cache.
  private fixtureLinks: string[] = [];

  constructor(repoRoot = resolveRepoRoot()) {
    this.repoRoot = repoRoot;
  }

  static create(): ChildCliHarness {
    const harness = new ChildCliHarness();
    harness.create();
    return harness;
  }

  /**
   * Materialize a harness from the cached seeded worktree/home templates
   * (git seed commit + sd init already done) plus a copy of dist/bundle.
   * Measured setup ~0.3s vs ~1.3s for create+buildBundle+seedCommit+adopt.
   */
  static createSeeded(repoRoot = resolveRepoRoot()): ChildCliHarness {
    const harness = new ChildCliHarness(repoRoot);
    harness.createFromSeededTemplate();
    return harness;
  }

  create(): this {
    this.allocateTempRoots();
    fs.writeFileSync(path.join(this.home, ".gitconfig-empty"), "", "utf8");
    this.applyFixtureEnv();
    execFileSync("git", ["init", "-q"], {
      cwd: this.worktreeRoot,
      env: this.env,
      stdio: "pipe",
      encoding: "utf8",
    });
    fs.appendFileSync(
      path.join(this.worktreeRoot, ".git", "config"),
      "\n[maintenance]\n\tauto = false\n[gc]\n\tauto = 0\n" +
        '[user]\n\temail = "fixture@soda.test"\n\tname = "soda fixture"\n',
      "utf8",
    );
    return this;
  }

  createFromSeededTemplate(): this {
    const templates = ensureSeededChildCliTemplates(this.repoRoot);
    this.allocateTempRoots();
    fs.cpSync(templates.worktree, this.worktreeRoot, { recursive: true });
    fs.cpSync(templates.home, this.home, { recursive: true });
    this.applyFixtureEnv();
    this.buildBundle();
    // meta.json records the template build path; rewrite to this worktree so
    // doctor/path-sensitive callers see the live root. opened tolerates stale
    // repoPath, but keeping it honest is cheap.
    const metaPath = path.join(this.worktreeRoot, ".sd", "meta.json");
    if (fs.existsSync(metaPath)) {
      type AssertionContract = { repoPath?: string };
const meta = /* SAFETY: asserted as AssertionContract. */ JSON.parse(fs.readFileSync(metaPath, "utf8")) as AssertionContract;
      meta.repoPath = this.worktreeRoot;
      fs.writeFileSync(metaPath, `${JSON.stringify(meta, null, 2)}\n`, "utf8");
    }
    return this;
  }

  private allocateTempRoots(): void {
    this.worktreeRoot = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-child-worktree-")));
    this.home = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-child-home-")));
    const distRoot = path.join(this.repoRoot, "dist");
    fs.mkdirSync(distRoot, { recursive: true });
    this.bundleDir = fs.realpathSync(fs.mkdtempSync(path.join(distRoot, "child-bundle-")));
  }

  private applyFixtureEnv(): void {
    this.env = {
      ...process.env,
      HOME: this.home,
      USERPROFILE: this.home,
      LOCALAPPDATA: path.join(this.home, "AppData", "Local"),
      GIT_CONFIG_GLOBAL: path.join(this.home, ".gitconfig-empty"),
      GIT_CONFIG_SYSTEM: process.platform === "win32" ? "NUL" : "/dev/null",
      GIT_AUTHOR_NAME: "soda fixture",
      GIT_AUTHOR_EMAIL: "fixture@soda.test",
      GIT_COMMITTER_NAME: "soda fixture",
      GIT_COMMITTER_EMAIL: "fixture@soda.test",
      GIT_AUTHOR_DATE: "2024-01-02T03:04:05+00:00",
      GIT_COMMITTER_DATE: "2024-01-02T03:04:05+00:00",
    };
    delete this.env.NODE_OPTIONS;
  }

  buildBundle(): void {
    // Prefer a copy of the shared dist/bundle when present. Interleaved n=3 wall
    // medians on opened-streaming-flatcost: rebuild 107322ms → copy 52065ms
    // (-51.5%). Each harness still owns its own outdir (bundle.mjs wipes it).
    const sharedBundle = path.join(this.repoRoot, "dist", "bundle");
    const sharedCli = path.join(sharedBundle, "cli.js");
    if (fs.existsSync(sharedCli)) {
      fs.cpSync(sharedBundle, this.bundleDir, { recursive: true });
      return;
    }
    const result = spawnSync(process.execPath, ["scripts/bundle.mjs", "--outdir", this.bundleDir], {
      cwd: this.repoRoot,
      env: this.env,
      encoding: "utf8",
    });
    if (result.status !== 0) {
      throw new Error(`bundle failed (exit ${result.status}): ${result.stderr}`);
    }
  }

  /** Stage the named paths and commit them, so test files never import subprocess APIs. */
  seedCommit(paths: string[], message: string): void {
    execFileSync("git", ["add", ...paths], {
      cwd: this.worktreeRoot,
      env: this.env,
      stdio: "pipe",
      encoding: "utf8",
    });
    execFileSync("git", ["commit", "-qm", message], {
      cwd: this.worktreeRoot,
      env: this.env,
      stdio: "pipe",
      encoding: "utf8",
    });
  }

  adopt(): void {
    const cliPath = path.join(this.bundleDir, "cli.js");
    const result = spawnSync(process.execPath, [cliPath, "init"], {
      cwd: this.worktreeRoot,
      env: this.env,
      encoding: "utf8",
    });
    if (result.status !== 0) {
      throw new Error(`sd init failed (exit ${result.status}): ${result.stderr}`);
    }
  }

  async runStatus(options: RunStatusOptions): Promise<RunStatusResult> {
    return this.runCli("status", options);
  }

  async runOpened(options: RunStatusOptions): Promise<RunStatusResult> {
    return this.runCli("opened", options);
  }

  private async runCli(command: string, { heapMb, args = [], collectOutput = false }: RunStatusOptions): Promise<RunStatusResult> {
    const cliPath = path.join(this.bundleDir, "cli.js");
    const child = spawn(process.execPath, [`--max-old-space-size=${heapMb}`, cliPath, command, ...args], {
      cwd: this.worktreeRoot,
      env: this.env,
      stdio: ["ignore", "pipe", "pipe"],
    });

    const chunks: Buffer[] = [];
    let stderr = "";
    let stdoutBytes = 0;
    child.stdout?.on("data", (chunk) => {
      const buffer = Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk);
      stdoutBytes += buffer.length;
      if (collectOutput) {
        chunks.push(buffer);
      }
    });
    child.stderr?.on("data", (chunk) => {
      stderr += Buffer.isBuffer(chunk) ? chunk.toString("utf8") : chunk;
    });

    const status = await new Promise<number>((resolve, reject) => {
      child.once("error", reject);
      child.once("close", (code) => resolve(code ?? 1));
    });

    return {
      status,
      stdout: collectOutput ? Buffer.concat(chunks).toString("utf8") : "",
      stderr,
      stdoutBytes,
    };
  }

  /** Fixture directory shared by seed/trim so path length stays constant. */
  untrackedFixtureDir(): string {
    // One long segment keeps repo-relative paths near 195 chars for heap-retention
    // sensitivity without nested-directory walk cost on create/unlink. Interleaved
    // same-scope medians: long 44711ms vs deep-13 66556ms (n=3 each, all PASS).
    return path.join(this.worktreeRoot, "c".repeat(180));
  }

  /** Write `count` small untracked files into the worktree. */
  async seedUntracked(count: number): Promise<void> {
    // Long repo-relative paths are what peak memory retains per entry, so the
    // fixture keeps repo-relative paths around 195 characters. Every file shares
    // one directory and differs only by name, so the directory is created once.
    const dir = this.untrackedFixtureDir();
    fs.mkdirSync(dir, { recursive: true });
    const indices = Array.from({ length: count }, (_, i) => i);
    await forEachPooled(indices, async (i) => {
      await fsp.writeFile(path.join(dir, `file-${i.toString(36)}.txt`), `${i}\n`, "utf8");
    });
  }

  /**
   * Drop untracked fixture files with index >= keepCount. Indices match
   * seedUntracked naming (`file-${i.toString(36)}.txt`).
   */
  async trimUntrackedTo(keepCount: number): Promise<void> {
    const dir = this.untrackedFixtureDir();
    let names: string[];
    try {
      names = await fsp.readdir(dir);
    } catch (err) {
      if ((/* SAFETY: asserted as NodeJS.ErrnoException. */ err as NodeJS.ErrnoException).code === "ENOENT") {
        return;
      }
      throw err;
    }
    const doomed = names.filter((name) => {
      const match = /^file-([0-9a-z]+)\.txt$/i.exec(name);
      if (!match) {
        return false;
      }
      return Number.parseInt(match[1]!, 36) >= keepCount;
    });
    await forEachPooled(doomed, async (name) => {
      await fsp.unlink(path.join(dir, name));
    });
  }

  /**
   * Junction (Windows) or directory symlink (POSIX) a cached tiered untracked
   * tree into the worktree. Layout: `<long>/low` has `lowCount` files and
   * `<long>/extra` has `highCount - lowCount`. Unscoped `sd opened` sees
   * highCount entries; `sd opened <long>/low` sees lowCount. Microbench: 10k
   * pooled writes ~10s, junction attach ~4ms once the shared cache exists.
   */
  attachUntrackedTieredFixture(lowCount: number, highCount: number): AttachUntrackedTieredFixtureResultContract {
    if (!Number.isInteger(lowCount) || !Number.isInteger(highCount) || lowCount < 1 || highCount <= lowCount) {
      throw new Error(`attachUntrackedTieredFixture expects 1 <= low < high (got low=${lowCount}, high=${highCount})`);
    }
    const templateRoot = ensureTieredUntrackedTemplate(this.repoRoot, lowCount, highCount);
    const dest = this.untrackedFixtureDir();
    fs.mkdirSync(path.dirname(dest), { recursive: true });
    try {
      fs.lstatSync(dest);
      fs.rmSync(dest, { recursive: true, force: true });
    } catch (err) {
      if ((/* SAFETY: asserted as NodeJS.ErrnoException. */ err as NodeJS.ErrnoException).code !== "ENOENT") {
        throw err;
      }
    }
    const linkType = process.platform === "win32" ? "junction" : "dir";
    fs.symlinkSync(templateRoot, dest, linkType);
    this.fixtureLinks.push(dest);
    const highRel = path.basename(dest);
    return {
      highRel,
      lowRel: path.join(highRel, "low"),
    };
  }

  /** Wipe on-disk soda state and re-init so a second measurement is cold. */
  resetSodaState(): void {
    fs.rmSync(path.join(this.worktreeRoot, ".sd"), { recursive: true, force: true });
    this.adopt();
  }

  async destroy(): Promise<void> {
    for (const link of this.fixtureLinks.splice(0)) {
      try {
        fs.lstatSync(link);
        fs.unlinkSync(link);
      } catch {
        // Already gone or not a link; recursive remove below still owns cleanup.
      }
    }
    await Promise.all([
      removeTreePooled(this.worktreeRoot),
      removeTreePooled(this.home),
      removeTreePooled(this.bundleDir),
    ]);
  }
}

/**
 * Build-once tiered untracked fixture. Prefer repo `test-results/fixtures`
 * (warmed by prepare-tests) and fall back to os.tmpdir. Concurrent creators
 * race on the same marker path; the winner's tree is reused. Measured attach
 * path is a junction/symlink, not a copy (~4ms vs ~10s write of 10k files).
 */
/**
 * Build-once seeded worktree + home for ChildCliHarness.createSeeded.
 * Worktree has seed.txt committed and `sd init` already applied; home has the
 * matching isolated fixture env files. prepare-tests warms this pair.
 */
type EnsureSeededChildCliTemplatesResultContract = {
  worktree: string;
  home: string;
};
export function ensureSeededChildCliTemplates(repoRoot: string): EnsureSeededChildCliTemplatesResultContract {
  const dir = path.join(repoRoot, "test-results", "fixtures", "childcli-seeded-v1");
  const worktree = path.join(dir, "worktree");
  const home = path.join(dir, "home");
  const marker = path.join(dir, ".complete");
  if (fs.existsSync(marker) && fs.existsSync(path.join(worktree, "seed.txt")) && fs.existsSync(path.join(worktree, ".sd"))) {
    return { worktree, home };
  }
  const staging = `${dir}.building-${process.pid}-${Date.now()}`;
  fs.rmSync(staging, { recursive: true, force: true });
  const builder = new ChildCliHarness(repoRoot);
  try {
    builder.create();
    builder.buildBundle();
    fs.writeFileSync(path.join(builder.worktreeRoot, "seed.txt"), "seed\n", "utf8");
    builder.seedCommit(["seed.txt"], "seed");
    builder.adopt();
    fs.mkdirSync(staging, { recursive: true });
    fs.cpSync(builder.worktreeRoot, path.join(staging, "worktree"), { recursive: true });
    fs.cpSync(builder.home, path.join(staging, "home"), { recursive: true });
    fs.writeFileSync(path.join(staging, ".complete"), "seeded\n", "utf8");
  } finally {
    // Sync cleanup: this helper is called from prepare-tests and createSeeded.
    for (const root of [builder.worktreeRoot, builder.home, builder.bundleDir]) {
      if (root) {
        fs.rmSync(root, { recursive: true, force: true, maxRetries: 5 });
      }
    }
  }
  fs.mkdirSync(path.dirname(dir), { recursive: true });
  fs.rmSync(dir, { recursive: true, force: true });
  try {
    fs.renameSync(staging, dir);
  } catch {
    fs.rmSync(staging, { recursive: true, force: true });
    if (!fs.existsSync(marker)) {
      throw new Error(`failed to publish seeded child-cli templates at ${dir}`);
    }
  }
  return { worktree, home };
}

export function ensureTieredUntrackedTemplate(
  repoRoot: string,
  lowCount: number = OPENED_FLATCOST_LOW_MARK,
  highCount: number = OPENED_FLATCOST_HIGH_MARK,
): string {
  const name = `untracked-tiered-v1-${lowCount}-${highCount}`;
  // Repo-local first so prepare-tests leaves a durable warm fixture for the suite.
  // tmpdir is a secondary hit only when test-results was cleaned mid-session.
  const preferred = path.join(repoRoot, "test-results", "fixtures", name);
  const fallback = path.join(os.tmpdir(), "soda-childcli-fixtures", name);
  for (const root of [preferred, fallback]) {
    if (fs.existsSync(path.join(root, ".complete"))) {
      return root;
    }
  }
  const root = preferred;
  const marker = path.join(root, ".complete");
  const staging = `${root}.building-${process.pid}-${Date.now()}`;
  fs.rmSync(staging, { recursive: true, force: true });
  const lowDir = path.join(staging, "low");
  const extraDir = path.join(staging, "extra");
  fs.mkdirSync(lowDir, { recursive: true });
  fs.mkdirSync(extraDir, { recursive: true });
  for (let i = 0; i < lowCount; i += 1) {
    fs.writeFileSync(path.join(lowDir, `file-${i.toString(36)}.txt`), `${i}\n`, "utf8");
  }
  for (let i = lowCount; i < highCount; i += 1) {
    fs.writeFileSync(path.join(extraDir, `file-${i.toString(36)}.txt`), `${i}\n`, "utf8");
  }
  fs.writeFileSync(path.join(staging, ".complete"), `${lowCount}:${highCount}\n`, "utf8");
  fs.mkdirSync(path.dirname(root), { recursive: true });
  try {
    fs.renameSync(staging, root);
  } catch {
    // Another process finished first; drop our staging tree and use theirs.
    fs.rmSync(staging, { recursive: true, force: true });
    if (!fs.existsSync(marker)) {
      throw new Error(`failed to publish untracked tiered fixture at ${root}`);
    }
  }
  return root;
}

// Unlinking the leaves through a pool first turns the recursive remove into a
// walk over empty directories, which is what makes teardown of a large fixture
// cheap. Git marks its object files read-only on Windows, so a leaf unlink is
// allowed to fail; the recursive remove below is still responsible for the
// tree, and it retries and forces.
async function removeTreePooled(root: string): Promise<void> {
  let entries;
  try {
    entries = await fsp.readdir(root, { recursive: true, withFileTypes: true });
  } catch (err) {
    if ((/* SAFETY: asserted as NodeJS.ErrnoException. */ err as NodeJS.ErrnoException).code === "ENOENT") {
      return;
    }
    throw err;
  }
  const files = entries.filter((entry) => entry.isFile() || entry.isSymbolicLink());
  await forEachPooled(files, async (entry) => {
    try {
      await fsp.unlink(path.join(entry.parentPath, entry.name));
    } catch {
      // Leave stubborn leaves to the forced recursive remove.
    }
  });
  await fsp.rm(root, { recursive: true, force: true, maxRetries: 5 });
}

function resolveRepoRoot(startDir = process.cwd()): string {
  const candidates = [path.resolve(startDir), path.resolve(path.dirname(fileURLToPath(import.meta.url)))];
  for (const candidate of candidates) {
    let current = candidate;
    while (true) {
      const packageJsonPath = path.join(current, "package.json");
      if (fs.existsSync(packageJsonPath)) {
        try {
          type AssertionContract2 = { name?: string };
const packageJson = /* SAFETY: asserted as AssertionContract2. */ JSON.parse(fs.readFileSync(packageJsonPath, "utf8")) as AssertionContract2;
          if (packageJson.name === "soda") {
            return current;
          }
        } catch {
          // Ignore invalid package.json and keep walking upward.
        }
      }
      const parent = path.dirname(current);
      if (parent === current) {
        break;
      }
      current = parent;
    }
  }
  throw new Error(`unable to locate the soda repo root starting from ${process.cwd()}`);
}
