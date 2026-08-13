import { strict as assert } from "node:assert";
import { existsSync } from "node:fs";
import { mkdtemp, readFile, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { describe, it } from "node:test";
import { runChild } from "../support/childProcess.js";

function runningFromCompiledMirror(): boolean {
  const current = process.cwd();
  return path.basename(current) === "compiled" && path.basename(path.dirname(current)) === "test-results";
}

function repositoryRoot(): string {
  return runningFromCompiledMirror() ? path.resolve(process.cwd(), "..", "..") : process.cwd();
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
    // init-non-empty is the remaining contract-lane file with child-sd git while
    // parent stays at 0 (vdiff workers no longer spawn git under the FS cuts).
    const targetRel = "test/contracts/git/init-non-empty-dir-contract.test";
    // Nest the same runner mode as the outer suite. A leftover compiled tree must
    // not force precompiled when the public path is source+tsx.
    const compiledRunner = path.join(root, "test-results", "compiled", "test", "run.mjs");
    const usePrecompiled = runningFromCompiledMirror() && existsSync(compiledRunner);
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
        `${targetRel}.js`,
      ]
      : [
        path.join(root, "test", "run.mjs"),
        "--mode",
        "prod",
        "--concurrency",
        "1",
        "--report",
        reportPath,
        `${targetRel}.ts`,
      ];

    try {
      const result = await runChild(process.execPath, runnerArgs, root);
      assert.equal(result.status, 0, result.stderr || result.stdout);

      const report = JSON.parse(await readFile(reportPath, "utf8")) as {
        files?: Array<{
          file?: string;
          gitSpawns?: number;
          descendantGitSpawns?: number;
        }>;
      };
      const targetContract = report.files?.find((entry) =>
        endsWithContract(entry.file, targetRel),
      );
      assert.ok(targetContract, "nested contract report should include the init-non-empty contract");
      const parentSpawns = Number(targetContract.gitSpawns);
      const descendantSpawns = Number(targetContract.descendantGitSpawns);
      assert.equal(parentSpawns, 0, "init-non-empty fixture owns zero parent git spawns");
      assert.ok(
        descendantSpawns > 0,
        "init-non-empty should report descendant git spawns from child sd",
      );
      // Parent counter is in-process instrumentation; descendant is the child
      // git trace. They must stay separate ledgers (not double-count).
      assert.notEqual(
        parentSpawns,
        descendantSpawns,
        "descendant spawns must not be folded into the parent counter",
      );
    } finally {
      await rm(reportDir, { recursive: true, force: true });
    }
  });
});
