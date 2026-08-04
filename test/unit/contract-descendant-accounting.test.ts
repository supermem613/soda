import { strict as assert } from "node:assert";
import { spawn } from "node:child_process";
import { mkdtemp, readFile, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { describe, it } from "node:test";

interface ChildResult {
  status: number;
  stdout: string;
  stderr: string;
}

function runChild(
  command: string,
  args: readonly string[],
  cwd: string,
): Promise<ChildResult> {
  return new Promise((resolve, reject) => {
    const child = spawn(command, args, {
      cwd,
      env: { ...process.env },
      shell: false,
      windowsHide: true,
    });
    const stdout: Buffer[] = [];
    const stderr: Buffer[] = [];
    let settled = false;

    child.stdout.on("data", (chunk: Buffer) => stdout.push(chunk));
    child.stderr.on("data", (chunk: Buffer) => stderr.push(chunk));
    child.once("error", (error) => {
      if (!settled) {
        settled = true;
        reject(error);
      }
    });
    child.once("close", (code) => {
      if (!settled) {
        settled = true;
        resolve({
          status: code ?? -1,
          stdout: Buffer.concat(stdout).toString("utf8"),
          stderr: Buffer.concat(stderr).toString("utf8"),
        });
      }
    });
  });
}

function repositoryRoot(): string {
  const current = process.cwd();
  return path.basename(current) === "compiled" && path.basename(path.dirname(current)) === "test-results"
    ? path.resolve(current, "..", "..")
    : current;
}

describe("descendant Git accounting", () => {
  it("runner reports descendant git from child sd contracts", async () => {
    const reportDir = await mkdtemp(path.join(tmpdir(), "soda-descendant-accounting-"));
    const reportPath = path.join(reportDir, "runner-report.json");
    const root = repositoryRoot();

    try {
      const result = await runChild(
        process.execPath,
        [
          path.join(root, "test", "run.mjs"),
          "--mode",
          "prod",
          "--concurrency",
          "1",
          "--report",
          reportPath,
          "test/contracts/git/init-non-empty-dir-contract.test.ts",
          "test/contracts/vdiff/vdiff-nonblocking-subprocess.test.ts",
        ],
        root,
      );
      assert.equal(result.status, 0, result.stderr || result.stdout);

      const report = JSON.parse(await readFile(reportPath, "utf8")) as {
        files?: Array<{
          file?: string;
          gitSpawns?: number;
          descendantGitSpawns?: number;
        }>;
      };
      const contract = report.files?.find((entry) =>
        String(entry.file).replace(/\\/g, "/").endsWith("test/contracts/git/init-non-empty-dir-contract.test.ts"),
      );
      const vdiffContract = report.files?.find((entry) =>
        String(entry.file).replace(/\\/g, "/").endsWith("test/contracts/vdiff/vdiff-nonblocking-subprocess.test.ts"),
      );
      assert.ok(contract, "nested contract report should include the init-non-empty-dir contract");
      assert.ok(
        Number(contract.descendantGitSpawns) > 0,
        "init-non-empty-dir should report descendant git spawns",
      );
      assert.equal(
        Number(contract.gitSpawns),
        0,
        "descendants must stay out of the parent count",
      );
      assert.ok(vdiffContract, "nested contract report should include the vdiff contract");
      assert.ok(
        Number(vdiffContract.descendantGitSpawns) > 0,
        "vdiff should report descendant git spawns",
      );
      assert.ok(
        Number(vdiffContract.gitSpawns) > 0,
        "fixture-owned parent accounting remains intact",
      );
    } finally {
      await rm(reportDir, { recursive: true, force: true });
    }
  });
});
