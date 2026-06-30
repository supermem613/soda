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
        import { parentPort, workerData } from "node:worker_threads";
        import { spawnSync } from "node:child_process";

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
        type: "module",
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
  it("runs sd init against a real git repository", async () => {
    const root = mkTempDir("soda-bootstrap-init-");
    const home = mkTempDir("soda-bootstrap-home-");
    const env = makeEnv(home);
    const repoDir = path.join(root, "repo");
    fs.mkdirSync(repoDir, { recursive: true });

    try {
      const init = await runSd(["init"], repoDir, env);
      assert.equal(init.status, 0, `sd init failed: ${init.stderr || init.stdout}`);
      const insideGit = await runGit(["rev-parse", "--is-inside-work-tree"], repoDir, env);
      assert.equal(insideGit.status, 0, `git rev-parse failed: ${insideGit.stderr || insideGit.stdout}`);
      assert.equal(insideGit.stdout.trim(), "true");
    } finally {
      fs.rmSync(root, { recursive: true, force: true });
      fs.rmSync(home, { recursive: true, force: true });
    }
  });

  it("runs sd connect against a real local bare repository", async () => {
    const root = mkTempDir("soda-bootstrap-connect-");
    const home = mkTempDir("soda-bootstrap-home-");
    const env = makeEnv(home);
    const sourceDir = path.join(root, "source");
    const remoteDir = path.join(root, "remote.git");
    const repoDir = path.join(root, "repo");
    fs.mkdirSync(sourceDir, { recursive: true });
    fs.mkdirSync(repoDir, { recursive: true });

    try {
      assert.equal((await runGit(["init"], sourceDir, env)).status, 0, "source repo init");
      assert.equal((await runGit(["config", "user.name", "Test User"], sourceDir, env)).status, 0);
      assert.equal((await runGit(["config", "user.email", "test@example.com"], sourceDir, env)).status, 0);
      fs.writeFileSync(path.join(sourceDir, "README.md"), "hello\n");
      assert.equal((await runGit(["add", "README.md"], sourceDir, env)).status, 0);
      assert.equal((await runGit(["commit", "-m", "init"], sourceDir, env)).status, 0, "source repo commit");
      assert.equal((await runGit(["init", "--bare", remoteDir], root, env)).status, 0, "remote init");
      assert.equal((await runGit(["remote", "add", "origin", remoteDir], sourceDir, env)).status, 0);
      assert.equal((await runGit(["push", "origin", "HEAD:main"], sourceDir, env)).status, 0, "source push");
      assert.equal((await runGit(["init", "-b", "main"], repoDir, env)).status, 0, "target repo init");

      const connect = await runSd(["connect", remoteDir], repoDir, env);
      assert.equal(connect.status, 0, `sd connect failed: ${connect.stderr || connect.stdout}`);
      const remoteUrl = await runGit(["remote", "get-url", "origin"], repoDir, env);
      assert.equal(remoteUrl.status, 0, `git remote get-url failed: ${remoteUrl.stderr || remoteUrl.stdout}`);
      assert.equal(remoteUrl.stdout.trim(), remoteDir);
    } finally {
      fs.rmSync(root, { recursive: true, force: true });
      fs.rmSync(home, { recursive: true, force: true });
    }
  });

  it("runs sd clone from a real local bare repository", async () => {
    const root = mkTempDir("soda-bootstrap-clone-");
    const home = mkTempDir("soda-bootstrap-home-");
    const env = makeEnv(home);
    const sourceDir = path.join(root, "source");
    const remoteDir = path.join(root, "remote.git");
    const cloneDir = path.join(root, "clone");
    fs.mkdirSync(sourceDir, { recursive: true });

    try {
      assert.equal((await runGit(["init"], sourceDir, env)).status, 0, "source repo init");
      assert.equal((await runGit(["config", "user.name", "Test User"], sourceDir, env)).status, 0);
      assert.equal((await runGit(["config", "user.email", "test@example.com"], sourceDir, env)).status, 0);
      fs.writeFileSync(path.join(sourceDir, "README.md"), "hello\n");
      assert.equal((await runGit(["add", "README.md"], sourceDir, env)).status, 0);
      assert.equal((await runGit(["commit", "-m", "init"], sourceDir, env)).status, 0, "source repo commit");
      assert.equal((await runGit(["init", "--bare", remoteDir], root, env)).status, 0, "remote init");
      assert.equal((await runGit(["remote", "add", "origin", remoteDir], sourceDir, env)).status, 0);
      assert.equal((await runGit(["push", "origin", "HEAD:main"], sourceDir, env)).status, 0, "source push");

      const clone = await runSd(["clone", remoteDir, cloneDir], root, env);
      assert.equal(clone.status, 0, `sd clone failed: ${clone.stderr || clone.stdout}`);
      const insideGit = await runGit(["rev-parse", "--is-inside-work-tree"], cloneDir, env);
      assert.equal(insideGit.status, 0, `git rev-parse failed: ${insideGit.stderr || insideGit.stdout}`);
      assert.equal(insideGit.stdout.trim(), "true");
    } finally {
      fs.rmSync(root, { recursive: true, force: true });
      fs.rmSync(home, { recursive: true, force: true });
    }
  });
});
