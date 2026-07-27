import { execFileSync, spawn, spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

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
      "\n[maintenance]\n\tauto = false\n[gc]\n\tauto = 0\n",
      "utf8",
    );
    execFileSync("git", ["config", "user.email", "fixture@soda.test"], {
      cwd: this.worktreeRoot,
      env: this.env,
      stdio: "pipe",
      encoding: "utf8",
    });
    execFileSync("git", ["config", "user.name", "soda fixture"], {
      cwd: this.worktreeRoot,
      env: this.env,
      stdio: "pipe",
      encoding: "utf8",
    });
    return this;
  }

  buildBundle(): void {
    const result = spawnSync(process.execPath, ["scripts/bundle.mjs"], {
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
    const cliPath = path.join(this.repoRoot, "dist", "bundle", "cli.js");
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
    const cliPath = path.join(this.repoRoot, "dist", "bundle", "cli.js");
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

  /** Write `count` small untracked files into the worktree iteratively. */
  seedUntracked(count: number): void {
    // Long repo-relative paths are what peak memory retains per entry, so the
    // fixture mirrors the benchmark harness with a deep component path around
    // 195 characters. Every file shares the one deep directory and differs only
    // by name, so the directory is created once.
    const parts: string[] = [];
    for (let depth = 0; depth < 13; depth += 1) {
      parts.push(`component${String(depth).padStart(4, "0")}`);
    }
    const dir = path.join(this.worktreeRoot, ...parts);
    fs.mkdirSync(dir, { recursive: true });
    for (let i = 0; i < count; i += 1) {
      fs.writeFileSync(path.join(dir, `file-${i.toString(36)}.txt`), `${i}\n`, "utf8");
    }
  }

  destroy(): void {
    fs.rmSync(this.worktreeRoot, { recursive: true, force: true, maxRetries: 5 });
    fs.rmSync(this.home, { recursive: true, force: true, maxRetries: 5 });
  }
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

