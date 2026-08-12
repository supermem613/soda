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

  constructor(repoRoot = resolveRepoRoot()) {
    this.repoRoot = repoRoot;
  }

  static create(): ChildCliHarness {
    const harness = new ChildCliHarness();
    harness.create();
    return harness;
  }

  create(): this {
    this.worktreeRoot = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-child-worktree-")));
    this.home = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-child-home-")));
    const distRoot = path.join(this.repoRoot, "dist");
    fs.mkdirSync(distRoot, { recursive: true });
    this.bundleDir = fs.realpathSync(fs.mkdtempSync(path.join(distRoot, "child-bundle-")));
    fs.writeFileSync(path.join(this.home, ".gitconfig-empty"), "", "utf8");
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
      if ((err as NodeJS.ErrnoException).code === "ENOENT") {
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

  /** Wipe on-disk soda state and re-init so a second measurement is cold. */
  resetSodaState(): void {
    fs.rmSync(path.join(this.worktreeRoot, ".sd"), { recursive: true, force: true });
    this.adopt();
  }

  async destroy(): Promise<void> {
    await Promise.all([
      removeTreePooled(this.worktreeRoot),
      removeTreePooled(this.home),
      removeTreePooled(this.bundleDir),
    ]);
  }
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
    if ((err as NodeJS.ErrnoException).code === "ENOENT") {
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
          const packageJson = JSON.parse(fs.readFileSync(packageJsonPath, "utf8")) as { name?: string };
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
