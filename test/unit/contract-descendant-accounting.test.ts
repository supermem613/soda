import { strict as assert } from "node:assert";
import { existsSync } from "node:fs";
import { mkdtemp, readFile, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { describe, it } from "node:test";
import { runChild } from "../support/childProcess.js";

function repositoryRoot(): string {
  const current = process.cwd();
  return path.basename(current) === "compiled" && path.basename(path.dirname(current)) === "test-results"
    ? path.resolve(current, "..", "..")
    : current;
}

function endsWithContract(file: unknown, suffixWithoutExt: string): boolean {
  const normalized = String(file).replace(/\\/g, "/");
  return normalized.endsWith(`${suffixWithoutExt}.ts`) || normalized.endsWith(`${suffixWithoutExt}.js`);
}

describe("descendant Git accounting", () => {
  it("runner reports descendant git from child sd contracts", async () => {
    const reportDir = await mkdtemp(path.join(tmpdir(), "soda-descendant-accounting-"));
    const reportPath = path.join(reportDir, "runner-report.json");
    const root = repositoryRoot();
    // Prefer the precompiled runner when the outer suite already emitted it.
    // That matches CI and avoids depending on worker tsx loading for nested source.
    const compiledRunner = path.join(root, "test-results", "compiled", "test", "run.mjs");
    const usePrecompiled = existsSync(compiledRunner);
    const runnerArgs = usePrecompiled
      ? [
          compiledRunner,
          "--precompiled",
          "--mode",
          "prod",
          "--concurrency",
          "1",
          "--report",
          reportPath,
          "test/contracts/git/init-non-empty-dir-contract.test.js",
          "test/contracts/vdiff/vdiff-nonblocking-subprocess.test.js",
        ]
      : [
          path.join(root, "test", "run.mjs"),
          "--mode",
          "prod",
          "--concurrency",
          "1",
          "--report",
          reportPath,
          "test/contracts/git/init-non-empty-dir-contract.test.ts",
          "test/contracts/vdiff/vdiff-nonblocking-subprocess.test.ts",
        ];

    try {
      const result = await runChild(
        process.execPath,
        runnerArgs,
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
        endsWithContract(entry.file, "test/contracts/git/init-non-empty-dir-contract.test"),
      );
      const vdiffContract = report.files?.find((entry) =>
        endsWithContract(entry.file, "test/contracts/vdiff/vdiff-nonblocking-subprocess.test"),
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
