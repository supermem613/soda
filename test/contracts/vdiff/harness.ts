import { spawn } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { pathToFileURL } from "node:url";
import { realRunCheck, requireGitBackend, type CommandResult } from "../../../src/platform/proc.js";
import { materializePlainSeed } from "../git/plain-seed.js";
import { removeTempDir } from "../../support/temp.js";
import { isRuntimeString } from "../../../src/domain/runtime-type.js";

function repoRoot(): string {
  const cwd = process.cwd();
  return cwd.endsWith(path.join("test-results", "compiled"))
    ? path.resolve(cwd, "..", "..")
    : cwd;
}

const DIST_CLI = path.join(repoRoot(), "dist", "bundle", "cli.js");
const CHILD_GIT_TRACE_ENV = "SODA_TEST_DESCENDANT_GIT_TRACE";

export class VdiffContractRepo {
  readonly cwd: string;
  readonly home: string;

  constructor() {
    this.cwd = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-vdiff-contract-cwd-")));
    this.home = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-vdiff-contract-home-")));
    fs.writeFileSync(path.join(this.home, ".gitconfig-empty"), "");
    // Zero-git SETUP: plain tip already has identity + a committed worktree.
    materializePlainSeed(this.cwd);
  }

  writeFile(relativePath: string, content: string): void {
    const target = path.join(this.cwd, relativePath);
    fs.mkdirSync(path.dirname(target), { recursive: true });
    fs.writeFileSync(target, content, "utf8");
  }

  commit(relativePath: string, content: string, message: string): void {
    this.writeFile(relativePath, content);
    this.runGit(["add", relativePath]);
    this.runGit(["commit", "-qm", message]);
  }

  runSd(args: string[], timeoutMs = 10_000): CommandResult {
    return realRunCheck(process.execPath, [DIST_CLI, ...args], this.cwd, timeoutMs, this.childEnv());
  }

  /** Async CLI launch so dual vdiff cold starts can overlap on the exclusive wall. */
  runSdAsync(args: string[], timeoutMs = 10_000): Promise<CommandResult> {
    return new Promise((resolve) => {
      const child = spawn(process.execPath, [DIST_CLI, ...args], {
        cwd: this.cwd,
        env: this.childEnv(),
        windowsHide: true,
      });
      let stdout = "";
      let stderr = "";
      let settled = false;
      const finish = (status: number, errText?: string) => {
        if (settled) {
          return;
        }
        settled = true;
        clearTimeout(timer);
        resolve({
          status,
          stdout,
          stderr: errText ? `${stderr}${stderr ? "\n" : ""}${errText}` : stderr,
        });
      };
      const timer = setTimeout(() => {
        try {
          child.kill();
        } catch {
          // ignore
        }
        finish(124, "timeout");
      }, timeoutMs);
      child.stdout?.on("data", (chunk: Buffer | string) => {
        stdout += String(chunk);
      });
      child.stderr?.on("data", (chunk: Buffer | string) => {
        stderr += String(chunk);
      });
      child.on("error", (error) => finish(-1, error.message));
      child.on("close", (code) => finish(code ?? -1));
    });
  }

  async destroy(): Promise<void> {
    await this.reapDetachedWorkers();
    try {
      removeTempDir(this.cwd);
    } catch (error) {
      const code = (/* SAFETY: asserted as NodeJS.ErrnoException. */ error as NodeJS.ErrnoException).code;
      if (code !== "EBUSY" && code !== "ENOTEMPTY" && code !== "EPERM") {
        throw error;
      }
      // A worker can publish its session record after the first directory scan.
      // Reap that late record before surfacing a cleanup failure.
      await this.reapDetachedWorkers();
      removeTempDir(this.cwd);
    }
    removeTempDir(this.home);
  }

  private async reapDetachedWorkers(): Promise<void> {
    const sessionDir = path.join(this.cwd, ".sd", "vdiff");
    let entries: string[];
    try {
      entries = fs.readdirSync(sessionDir);
    } catch {
      return;
    }

    for (const entry of entries) {
      if (!entry.startsWith(".sd-vdiff-") || !entry.endsWith(".json")) {
        continue;
      }

      const sessionPath = path.join(sessionDir, entry);
      try {
        const parsed = /* SAFETY: asserted as { workerPid?: unknown; pid?: unknown; url?: unknown; }. */ JSON.parse(fs.readFileSync(sessionPath, "utf8")) as {
          workerPid?: unknown;
          pid?: unknown;
          url?: unknown;
        };
        const pid = Number(parsed.workerPid ?? parsed.pid);
        if (!Number.isInteger(pid) || pid <= 0) {
          continue;
        }

        const url = isRuntimeString(parsed.url) && parsed.url.length > 0 ? parsed.url : undefined;
        if (url) {
          await this.bestEffortShutdown(url);
        }

        if (this.isProcessAlive(pid)) {
          try {
            process.kill(pid);
          } catch {
            // ignore
          }
        }

        await this.waitForWorkerExit(pid);
      } catch {
        // ignore malformed or inaccessible session records
      }
    }
  }

  private async bestEffortShutdown(url: string): Promise<void> {
    const serverUrl = new URL(url);
    const shutdownUrl = new URL("/shutdown", serverUrl);
    shutdownUrl.search = serverUrl.search;

    try {
      await fetch(shutdownUrl, { method: "POST", signal: AbortSignal.timeout(1_000) });
    } catch {
      // ignore
    }
  }

  private async waitForWorkerExit(pid: number): Promise<void> {
    const deadline = Date.now() + 5_000;
    while (Date.now() < deadline) {
      if (!this.isProcessAlive(pid)) {
        return;
      }
      await new Promise((resolve) => setTimeout(resolve, 25));
    }
  }

  private isProcessAlive(pid: number): boolean {
    try {
      process.kill(pid, 0);
      return true;
    } catch {
      return false;
    }
  }

  private runGit(args: string[]): void {
    const result = requireGitBackend().run(args, { cwd: this.cwd });
    if (result.status !== 0) {
      throw new Error(`git ${args.join(" ")} failed: ${result.stderr || result.stdout.toString("utf8")}`);
    }
  }

  private childEnv(): NodeJS.ProcessEnv {
    const env = { ...process.env };
    delete env.NODE_OPTIONS;
    env.HOME = this.home;
    env.USERPROFILE = this.home;
    env.LOCALAPPDATA = path.join(this.home, "AppData", "Local");
    env.GIT_CONFIG_GLOBAL = path.join(this.home, ".gitconfig-empty");
    env.GIT_CONFIG_SYSTEM = process.platform === "win32" ? "NUL" : "/dev/null";
    if (env[CHILD_GIT_TRACE_ENV]) {
      env.NODE_OPTIONS = `--import ${pathToFileURL(path.join(repoRoot(), "test", "support", "childGitTraceLoader.mjs")).href}`;
    }
    return env;
  }
}
