import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { Worker } from "node:worker_threads";

const skipAll = process.env.SODA_TEST_PAL !== "production";
const cliPath = fileURLToPath(new URL("../../dist/cli.js", import.meta.url));

function makeEnv(home: string): NodeJS.ProcessEnv {
  return {
    ...process.env,
    HOME: home,
    USERPROFILE: home,
    LOCALAPPDATA: path.join(home, "AppData", "Local"),
    GIT_CONFIG_GLOBAL: path.join(home, ".gitconfig-empty"),
    GIT_CONFIG_SYSTEM: process.platform === "win32" ? "NUL" : "/dev/null",
  };
}

function mkTempDir(prefix: string): string {
  return fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), prefix)));
}

function runProcess(command: string, args: readonly string[], cwd: string, env: NodeJS.ProcessEnv): Promise<{ status: number; stdout: string; stderr: string }> {
  return new Promise((resolve, reject) => {
    let settled = false;
    const worker = new Worker(
      String.raw`
        const { parentPort, workerData } = require("node:worker_threads");
        const { spawnSync } = require("node:child_process");

        const { command, args, cwd, env } = workerData;
        const result = spawnSync(command, args, {
          cwd,
          env,
          encoding: "utf8",
        });

        parentPort.postMessage({
          status: result.status ?? -1,
          stdout: result.stdout ?? "",
          stderr: result.stderr ?? "",
        });
      `,
      {
        eval: true,
        execArgv: [],
        workerData: { command, args, cwd, env },
      },
    );

    worker.on("message", (message) => {
      if (settled) {
        return;
      }
      settled = true;
      void worker.terminate();
      resolve(message as { status: number; stdout: string; stderr: string });
    });

    worker.on("error", (error) => {
      if (settled) {
        return;
      }
      settled = true;
      void worker.terminate();
      reject(error);
    });

    worker.on("exit", (code) => {
      if (!settled && code !== 0) {
        settled = true;
        reject(new Error(`worker exited with code ${code}`));
      }
    });
  });
}

async function runGit(args: string[], cwd: string, env: NodeJS.ProcessEnv): Promise<{ status: number; stdout: string; stderr: string }> {
  return runProcess("git", args, cwd, env);
}

async function runSd(args: string[], cwd: string, env: NodeJS.ProcessEnv): Promise<{ status: number; stdout: string; stderr: string }> {
  return runProcess(process.execPath, [cliPath, ...args], cwd, env);
}

describe("repo bootstrap production smoke", { skip: skipAll }, () => {
  it("refreshes the real git index for submitted paths that had unrelated staged content", async () => {
    const root = mkTempDir("soda-submit-index-refresh-");
    const home = mkTempDir("soda-bootstrap-home-");
    const env = makeEnv(home);
    const repoDir = path.join(root, "repo");
    fs.mkdirSync(repoDir, { recursive: true });

    try {
      assert.equal((await runGit(["init", "-b", "main"], repoDir, env)).status, 0, "repo init");
      assert.equal((await runGit(["config", "user.name", "Test User"], repoDir, env)).status, 0);
      assert.equal((await runGit(["config", "user.email", "test@example.com"], repoDir, env)).status, 0);
      fs.writeFileSync(path.join(repoDir, "tracked.txt"), "base\n");
      assert.equal((await runGit(["add", "tracked.txt"], repoDir, env)).status, 0);
      assert.equal((await runGit(["commit", "-m", "base"], repoDir, env)).status, 0, "base commit");

      fs.writeFileSync(path.join(repoDir, "tracked.txt"), "staged\n");
      assert.equal((await runGit(["add", "tracked.txt"], repoDir, env)).status, 0, "stage unrelated content");
      fs.writeFileSync(path.join(repoDir, "tracked.txt"), "submitted\n");

      const submit = await runSd(["submit", "-d", "submit worktree content"], repoDir, env);
      assert.equal(submit.status, 0, `sd submit failed: ${submit.stderr || submit.stdout}`);
      assert.equal((await runGit(["show", "HEAD:tracked.txt"], repoDir, env)).stdout, "submitted\n");
      assert.equal((await runGit(["diff", "--cached", "--", "tracked.txt"], repoDir, env)).stdout, "");
      assert.equal((await runGit(["diff", "--", "tracked.txt"], repoDir, env)).stdout, "");
      assert.equal((await runGit(["status", "--short", "--", "tracked.txt"], repoDir, env)).stdout, "");
    } finally {
      fs.rmSync(root, { recursive: true, force: true });
      fs.rmSync(home, { recursive: true, force: true });
    }
  });
});
