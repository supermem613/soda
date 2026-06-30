import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { fileURLToPath } from "node:url";
import { Worker } from "node:worker_threads";

const ALL_ZERO_COMMIT = "0000000000000000000000000000000000000000";
const skipAll = process.env.SODA_TEST_PAL !== "production";
const blameModulePath = fileURLToPath(new URL("../../dist/vdiff/blame.js", import.meta.url));

interface WorkerResult {
  baseCommit: string;
  records: Array<{
    commit: string;
    author: string;
    date: string;
    summary: string;
    synthetic: boolean;
    allZero: boolean;
  }>;
}

function runRealGitBlameProof(): Promise<WorkerResult> {
  return new Promise((resolve, reject) => {
    let settled = false;
    const worker = new Worker(
      String.raw`
        const { parentPort, workerData } = require("node:worker_threads");
        const fs = require("node:fs");
        const os = require("node:os");
        const path = require("node:path");
        const { spawnSync } = require("node:child_process");
        const { pathToFileURL } = require("node:url");

        function run(command, args, cwd) {
          const result = spawnSync(command, args, { cwd, env: process.env, encoding: "utf8" });
          if ((result.status ?? -1) !== 0) {
            throw new Error(command + " " + args.join(" ") + " failed: " + (result.stderr || result.stdout));
          }
          return result.stdout;
        }

        (async () => {
          const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-vdiff-blame-")));
          const home = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-vdiff-blame-home-")));
          process.env.HOME = home;
          process.env.USERPROFILE = home;
          process.env.LOCALAPPDATA = path.join(home, "AppData", "Local");
          process.env.GIT_CONFIG_GLOBAL = path.join(home, ".gitconfig-empty");
          process.env.GIT_CONFIG_SYSTEM = process.platform === "win32" ? "NUL" : "/dev/null";
          const repoDir = path.join(root, "repo");
          fs.mkdirSync(repoDir, { recursive: true });
          try {
            run("git", ["init", "-q"], repoDir);
            run("git", ["config", "user.name", "tester"], repoDir);
            run("git", ["config", "user.email", "tester@example.com"], repoDir);
            fs.writeFileSync(path.join(repoDir, "file.txt"), "alpha\nbeta\n");
            run("git", ["add", "file.txt"], repoDir);
            run("git", ["commit", "-qm", "base"], repoDir);
            const baseCommit = run("git", ["rev-parse", "HEAD"], repoDir).trim();
            const { blameRenderedContent } = await import(pathToFileURL(workerData.blameModulePath).href);
            const records = blameRenderedContent("alpha-changed\nbeta\n", { cwd: repoDir, repoRelPath: "file.txt" });
            parentPort.postMessage({ baseCommit, records });
          } finally {
            fs.rmSync(root, { recursive: true, force: true });
            fs.rmSync(home, { recursive: true, force: true });
          }
        })().catch((error) => {
          parentPort.postMessage({ error: error && error.stack ? error.stack : String(error) });
        });
      `,
      {
        eval: true,
        execArgv: [],
        workerData: { blameModulePath },
      },
    );

    worker.on("message", (message: WorkerResult | { error: string }) => {
      if (settled) {
        return;
      }
      settled = true;
      void worker.terminate();
      if ("error" in message) {
        reject(new Error(message.error));
        return;
      }
      resolve(message);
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

describe("vdiff blame interop", { skip: skipAll }, () => {
  it("blames rendered content against a real git repo with synthetic all-zero records", async () => {
    const { baseCommit, records } = await runRealGitBlameProof();
    assert.equal(records.length, 2, "rendered content should yield one blame record per line");

    const first = records[0];
    assert.equal(first.commit, ALL_ZERO_COMMIT);
    assert.equal(first.author, "External file (--contents)");
    assert.match(first.summary, /^Version of file\.txt from .+content\.txt$/);
    assert.equal(first.synthetic, true);
    assert.equal(first.allZero, true);
    assert.ok(first.date.length > 0, "synthetic blame record should include a date");

    const second = records[1];
    assert.equal(second.commit, baseCommit);
    assert.equal(second.author, "tester");
    assert.equal(second.summary, "base");
    assert.ok(second.date.length > 0, "real blame record should include an author-time value");
    assert.equal(second.synthetic, false);
    assert.equal(second.allZero, false);
  });
});
