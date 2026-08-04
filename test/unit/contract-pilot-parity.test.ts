import { strict as assert } from "node:assert";
import { existsSync } from "node:fs";
import { basename, dirname, resolve } from "node:path";
import test from "node:test";
import { pathToFileURL } from "node:url";

const pilotTool = resolve(process.cwd(), "scripts/verify-contract-pilot-parity.ts");

function repositoryRoot(): string {
  const cwd = process.cwd();
  return basename(cwd) === "compiled" && basename(dirname(cwd)) === "test-results"
    ? resolve(cwd, "..", "..")
    : cwd;
}

const baselineReport = {
  repoId: "opaque-repo-baseline",
  provenance: {
    source: "baseline-run",
    runId: "run-baseline",
    recordedAt: "2026-08-03T20:00:00.000Z",
  },
  durationMs: 1250,
  elapsedMs: 1248,
  testCounts: {
    total: 4,
    passed: 3,
    failed: 1,
    skipped: 0,
  },
  spawnCounts: {
    parent: 1,
    descendant: 2,
  },
  gitCalls: [
    {
      order: 0,
      argv: ["git", "status", "--short"],
      stateId: "state-status",
      outputId: "output-status",
      key: "status",
      status: 0,
      stdoutBytes: 24,
      stderrBytes: 0,
      origin: "parent",
      builder: "contract-pilot",
      ms: 2.5,
    },
    {
      order: 1,
      argv: ["git", "diff", "--name-only"],
      stateId: "state-diff",
      outputId: "output-diff",
      key: "diff",
      status: 0,
      stdoutBytes: 31,
      stderrBytes: 0,
      origin: "descendant",
      builder: "contract-pilot",
      ms: 7.25,
    },
  ],
};

const stableReport = {
  testCounts: {
    total: 4,
    passed: 3,
    failed: 1,
    skipped: 0,
  },
  spawnCounts: {
    parent: 1,
    descendant: 2,
  },
  gitCalls: [
    {
      order: 0,
      argv: ["git", "status", "--short"],
      stateId: "state-status",
      outputId: "output-status",
      key: "status",
      status: 0,
      stdoutBytes: 24,
      stderrBytes: 0,
      origin: "parent",
      builder: "contract-pilot",
    },
    {
      order: 1,
      argv: ["git", "diff", "--name-only"],
      stateId: "state-diff",
      outputId: "output-diff",
      key: "diff",
      status: 0,
      stdoutBytes: 31,
      stderrBytes: 0,
      origin: "descendant",
      builder: "contract-pilot",
    },
  ],
};

test("pilot parity compares stable contract behavior", async () => {
  assert.ok(existsSync(pilotTool), "contract pilot parity tool should exist");

  const { comparePilotReport, normalizePilotReport } = await import(
    pathToFileURL(
      resolve(
        repositoryRoot(),
        "test-results/compiled/scripts/verify-contract-pilot-parity.js",
      ),
    ).href
  );

  const currentReport = structuredClone(baselineReport);
  currentReport.repoId = "opaque-repo-current";
  currentReport.provenance = {
    source: "current-run",
    runId: "run-current",
    recordedAt: "2026-08-03T21:00:00.000Z",
  };
  currentReport.durationMs = 9876;
  currentReport.elapsedMs = 9874;
  currentReport.gitCalls[0].ms = 101.5;
  currentReport.gitCalls[1].ms = 0.25;

  assert.deepEqual(normalizePilotReport(baselineReport), stableReport);
  assert.deepEqual(normalizePilotReport(currentReport), stableReport);
  assert.doesNotThrow(() => comparePilotReport(baselineReport, currentReport));
  assert.deepEqual(baselineReport, {
    ...baselineReport,
    provenance: {
      source: "baseline-run",
      runId: "run-baseline",
      recordedAt: "2026-08-03T20:00:00.000Z",
    },
  });

  const mismatch = (
    change: (report: typeof baselineReport) => void,
    diagnostic: string,
  ) => {
    const report = structuredClone(baselineReport);
    change(report);
    assert.throws(() => comparePilotReport(baselineReport, report), {
      message: diagnostic,
    });
  };

  mismatch(
    (report) => {
      report.testCounts.total = 5;
    },
    "test count mismatch",
  );
  mismatch(
    (report) => {
      report.spawnCounts.descendant = 3;
    },
    "spawn count mismatch",
  );
  mismatch(
    (report) => {
      report.gitCalls[1].order = 0;
    },
    "git call order mismatch",
  );
  mismatch(
    (report) => {
      report.gitCalls[0].argv = ["git", "status", "--porcelain"];
    },
    "git argv mismatch",
  );
  mismatch(
    (report) => {
      report.gitCalls[0].key = "status-v2";
    },
    "git key mismatch",
  );
  mismatch(
    (report) => {
      report.gitCalls[0].stdoutBytes = 25;
    },
    "git output mismatch",
  );
  mismatch(
    (report) => {
      report.gitCalls[0].status = 1;
    },
    "git status mismatch",
  );
});
