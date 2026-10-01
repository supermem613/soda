import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import path from "node:path";
import { pathToFileURL } from "node:url";

const {
  analyzePairedObservations,
  conservativeInterval,
  npmCommand,
  resolveGateConfig,
  runGate,
  sdCommand,
} = await import(pathToFileURL(path.resolve("scripts", "perf-gate.mjs")).href);

describe("perf gate helpers", () => {
  it("selects the shell-free nested npm command by platform", () => {
    const win32NodeExecutable = "C:\\Program Files\\nodejs\\node.exe";
    const expectedCliPath = path.win32.join(
      path.win32.dirname(win32NodeExecutable),
      "node_modules",
      "npm",
      "bin",
      "npm-cli.js"
    );

    assert.deepStrictEqual(npmCommand("win32", win32NodeExecutable, path.posix), {
      executable: win32NodeExecutable,
      args: [expectedCliPath],
    });
    assert.deepStrictEqual(npmCommand("linux", "/usr/bin/node"), {
      executable: "npm",
      args: [],
    });
  });

  it("selects the shell-free sd command by platform", () => {
    assert.deepStrictEqual(
      sdCommand(
        "win32",
        "C:\\Program Files\\nodejs\\node.exe",
        "C:\\Users\\marcusm\\AppData\\Roaming\\npm\\sd.cmd"
      ),
      {
        executable: "C:\\Program Files\\nodejs\\node.exe",
        args: ["C:\\Users\\marcusm\\AppData\\Roaming\\npm\\node_modules\\soda\\dist\\cli.js"],
      }
    );
    assert.deepStrictEqual(sdCommand("linux", "/usr/bin/node"), {
      executable: "sd",
      args: [],
    });
  });

  it("calculates a deterministic conservative interval", () => {
    assert.deepStrictEqual(conservativeInterval([1.06, 1.02, 1.04]), {
      lower: 1.02,
      upper: 1.06,
      method: "min-max",
    });
  });

  it("defaults to characterization and validates caller-supplied enforcement authority", () => {
    assert.deepStrictEqual(resolveGateConfig([]), {
      base: null,
      runs: 1,
      warmups: 0,
      concurrency: 8,
      maxMs: 600_000,
      mode: "characterization",
      threshold: null,
      minPairs: null,
    });
    assert.throws(
      () => resolveGateConfig(["--mode", "enforcement"]),
      /requires an explicit threshold/
    );
    assert.throws(
      () => resolveGateConfig(["--mode", "enforcement", "--threshold", "1.05"]),
      /requires an explicit minPairs/
    );
    assert.deepStrictEqual(
      resolveGateConfig([
        "--base",
        "HEAD~1",
        "--runs",
        "2",
        "--warmups",
        "1",
        "--mode",
        "enforcement",
        "--threshold",
        "1.05",
        "--min-pairs",
        "2",
        "--concurrency",
        "4",
        "--max-ms",
        "240000",
      ]),
      {
        base: "HEAD~1",
        runs: 2,
        warmups: 1,
        concurrency: 4,
        maxMs: 240_000,
        mode: "enforcement",
        threshold: 1.05,
        minPairs: 2,
      }
    );
    assert.throws(() => resolveGateConfig(["--threshold", "0"]), /positive finite number/);
    assert.throws(() => resolveGateConfig(["--min-pairs", "0"]), /positive integer/);
  });
});

describe("paired perf analysis", () => {
  const pair = (base: number, candidate: number) => ({
    base: { elapsedMs: base, raw: `base-${base}` },
    candidate: { elapsedMs: candidate, raw: `candidate-${candidate}` },
  });

  it("retains raw pairs and reports characterization evidence without enforcing", () => {
    const observations = [pair(100, 104), pair(100, 105)];
    const result = analyzePairedObservations(observations, {
      mode: "characterization",
    });

    assert.strictEqual(result.status, "inconclusive");
    assert.strictEqual(result.reason, "characterization-does-not-enforce");
    assert.strictEqual(result.pairCount, 2);
    assert.deepStrictEqual(result.evidence.observations, observations);
    assert.deepStrictEqual(result.evidence.base.values, [100, 100]);
    assert.deepStrictEqual(result.evidence.candidate.values, [104, 105]);
    assert.deepStrictEqual(result.evidence.paired.ratios, [1.04, 1.05]);
    assert.deepStrictEqual(result.evidence.paired.deltas, [4, 5]);
    assert.deepStrictEqual(result.evidence.paired.ratioInterval, {
      lower: 1.04,
      upper: 1.05,
      method: "min-max",
    });
    assert.strictEqual(result.evidence.threshold, null);
  });

  it("enforces only with a positive threshold and enough caller-supplied pairs", () => {
    const passing = analyzePairedObservations(
      [pair(100, 104), pair(100, 105)],
      { mode: "enforcement", threshold: 1.05, minPairs: 2 }
    );
    assert.strictEqual(passing.status, "pass");
    assert.strictEqual(passing.evidence.threshold, 1.05);
    assert.strictEqual(passing.evidence.paired.ratioInterval.upper, 1.05);

    const regressed = analyzePairedObservations(
      [pair(100, 106), pair(100, 107)],
      { mode: "enforcement", threshold: 1.05, minPairs: 2 }
    );
    assert.strictEqual(regressed.status, "regression");
    assert.strictEqual(regressed.evidence.paired.ratioInterval.lower, 1.06);

    const insufficient = analyzePairedObservations(
      [pair(100, 106)],
      { mode: "enforcement", threshold: 1.05, minPairs: 2 }
    );
    assert.strictEqual(insufficient.status, "inconclusive");
    assert.strictEqual(insufficient.reason, "insufficient-paired-observations");
    assert.strictEqual(insufficient.pairCount, 1);
  });

  it("rejects incomplete enforcement authority", () => {
    assert.throws(
      () => analyzePairedObservations([], { mode: "enforcement", minPairs: 2 }),
      /requires an explicit threshold/
    );
    assert.throws(
      () => analyzePairedObservations([], { mode: "enforcement", threshold: 1.05 }),
      /requires an explicit minPairs/
    );
  });
});

describe("perf gate orchestration", () => {
  const createAdapters = ({
    baseSamples,
    candidateSamples,
    cleanupResult,
  }: {
    baseSamples: number[];
    candidateSamples: number[];
    cleanupResult: { removed: boolean };
  }) => {
    const loggerLines: string[] = [];
    let provisionCount = 0;
    let buildCount = 0;
    let cleanupCount = 0;
    let activeMeasurements = 0;
    let maxActiveMeasurements = 0;
    const measureOrder: string[] = [];
    const sampleIndex = { base: 0, candidate: 0 };

    return {
      logger: (line: string) => {
        loggerLines.push(line);
      },
      resolveBaseline: async () => ({ base: "base", repoRoot: process.cwd() }),
      provisionBaseline: async () => {
        provisionCount += 1;
        return { directory: path.resolve("baseline") };
      },
      buildSide: async (side: string) => {
        buildCount += 1;
        return side;
      },
      measureSide: async (side: "base" | "candidate") => {
        activeMeasurements += 1;
        maxActiveMeasurements = Math.max(maxActiveMeasurements, activeMeasurements);
        measureOrder.push(side);
        await Promise.resolve();
        const samples = side === "base" ? baseSamples : candidateSamples;
        const value = samples[sampleIndex[side]];
        sampleIndex[side] += 1;
        activeMeasurements -= 1;
        return { elapsedMs: value, side };
      },
      cleanup: async () => {
        cleanupCount += 1;
        return cleanupResult;
      },
      loggerLines,
      get provisionCount() {
        return provisionCount;
      },
      get buildCount() {
        return buildCount;
      },
      get cleanupCount() {
        return cleanupCount;
      },
      get maxActiveMeasurements() {
        return maxActiveMeasurements;
      },
      get measureOrder() {
        return measureOrder;
      },
    };
  };

  it("isolates alternating pairs, excludes warmups, and retains each raw observation", async () => {
    const adapters = createAdapters({
      baseSamples: [100, 100, 100],
      candidateSamples: [104, 104, 104],
      cleanupResult: { removed: true },
    });
    const result = await runGate({
      config: {
        base: null,
        runs: 2,
        warmups: 1,
        concurrency: 8,
        maxMs: 285_000,
        mode: "enforcement",
        threshold: 1.05,
        minPairs: 2,
      },
      resolveBaseline: adapters.resolveBaseline,
      provisionBaseline: adapters.provisionBaseline,
      buildSide: adapters.buildSide,
      measureSide: adapters.measureSide,
      cleanup: adapters.cleanup,
      logger: adapters.logger,
    });

    assert.strictEqual(result.status, "pass");
    assert.strictEqual(result.exitCode, 0);
    assert.strictEqual(adapters.maxActiveMeasurements, 1);
    assert.deepStrictEqual(adapters.measureOrder, [
      "base",
      "candidate",
      "candidate",
      "base",
      "base",
      "candidate",
    ]);
    assert.strictEqual(result.evidence.observations.length, 2);
    assert.deepStrictEqual(
      result.evidence.observations.map((observation: { base: { elapsedMs: number }; candidate: { elapsedMs: number } }) => [
        observation.base.elapsedMs,
        observation.candidate.elapsedMs,
      ]),
      [[100, 104], [100, 104]]
    );
    assert.strictEqual(adapters.provisionCount, 1);
    assert.strictEqual(adapters.buildCount, 2);
    assert.strictEqual(adapters.cleanupCount, 1);
  });

  it("gives cleanup failure precedence over the measured outcome", async () => {
    const adapters = createAdapters({
      baseSamples: [100],
      candidateSamples: [106],
      cleanupResult: { removed: false },
    });
    const result = await runGate({
      config: {
        base: null,
        runs: 1,
        warmups: 0,
        concurrency: 8,
        maxMs: 285_000,
        mode: "enforcement",
        threshold: 1.05,
        minPairs: 1,
      },
      resolveBaseline: adapters.resolveBaseline,
      provisionBaseline: adapters.provisionBaseline,
      buildSide: adapters.buildSide,
      measureSide: adapters.measureSide,
      cleanup: adapters.cleanup,
      logger: adapters.logger,
    });

    assert.strictEqual(result.status, "cleanup-failed");
    assert.strictEqual(result.exitCode, 3);
    assert.strictEqual(result.evidence.paired.ratioInterval.lower, 1.06);
    assert.ok(adapters.loggerLines.some((line: string) => line.includes("SUITE-PERF-CLEANUP-FAILED")));
  });
});
