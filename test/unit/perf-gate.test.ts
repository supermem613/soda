import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import path from "node:path";
import { pathToFileURL } from "node:url";

const {
  decideRegression,
  minSample,
  npmCommand,
  parseElapsedMs,
  resolveGateConfig,
  runGate,
  sdCommand,
  selectEntryForCwd,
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

  it("parses elapsed milliseconds from JSON", () => {
    assert.strictEqual(parseElapsedMs('{"elapsedMs":1234}'), 1234);
  });

  it("selects the minimum sample value", () => {
    assert.strictEqual(minSample([9, 3, 7]), 3);
  });

  it("reports regression details", () => {
    assert.deepStrictEqual(
      decideRegression({ baseMin: 100, candMin: 106, tolerance: 1.05 }),
      {
        baseMin: 100,
        candMin: 106,
        ratio: 1.06,
        tolerance: 1.05,
        regressed: true,
      }
    );
    assert.strictEqual(
      decideRegression({ baseMin: 100, candMin: 104, tolerance: 1.05 }).regressed,
      false
    );
  });

  it("selects the matching cwd entry", () => {
    assert.strictEqual(
      selectEntryForCwd([{ path: "X" }, { path: process.cwd() }], process.cwd()).path,
      process.cwd()
    );
  });

  it("uses argv-only defaults and overrides", () => {
    assert.deepStrictEqual(resolveGateConfig([]), {
      base: null,
      runs: 1,
      warmups: 0,
      tolerance: 1.05,
      concurrency: 8,
      maxMs: 285_000,
    });
    assert.deepStrictEqual(
      resolveGateConfig(["--base", "HEAD~1", "--runs", "2", "--warmups", "0", "--tolerance", "1.10", "--concurrency", "4", "--max-ms", "240000"]),
      {
        base: "HEAD~1",
        runs: 2,
        warmups: 0,
        tolerance: 1.10,
        concurrency: 4,
        maxMs: 240_000,
      }
    );
    assert.throws(() => resolveGateConfig(["--max-ms", "285001"]), /at most 285000/);
    assert.throws(() => resolveGateConfig(["--max-ms", "15000"]), /greater than 15000/);
  });
});

describe("perf gate orchestration", () => {
  it("orchestration cases", async () => {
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
      const measureOrder: string[] = [];

      return {
        logger: (line: string) => {
          loggerLines.push(line);
        },
        resolveBaseline: async () => baseSamples,
        provisionBaseline: async () => {
          provisionCount += 1;
        },
        buildSide: async (side: string) => {
          buildCount += 1;
          return side;
        },
        measureSide: async (side: string) => {
          measureOrder.push(side);
          return { elapsedMs: side === "base" ? baseSamples[0] : candidateSamples[0] };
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
        get measureOrder() {
          return measureOrder;
        },
      };
    };

    const config = {
      base: null,
      runs: 3,
      warmups: 0,
      tolerance: 1.05,
      concurrency: 8,
      maxMs: 285_000,
    };

    const caseA = createAdapters({
      baseSamples: [100, 101, 100],
      candidateSamples: [104, 103, 105],
      cleanupResult: { removed: true },
    });
    const exitA = await runGate({
      config,
      resolveBaseline: caseA.resolveBaseline,
      provisionBaseline: caseA.provisionBaseline,
      buildSide: caseA.buildSide,
      measureSide: caseA.measureSide,
      cleanup: caseA.cleanup,
      logger: caseA.logger,
    });
    assert.strictEqual(exitA, 0);
    assert.strictEqual(caseA.provisionCount, 1);
    assert.strictEqual(caseA.buildCount, 2);
    assert.deepStrictEqual(caseA.measureOrder, ["base", "candidate", "base", "candidate", "base", "candidate"]);
    assert.strictEqual(caseA.cleanupCount, 1);

    const caseB = createAdapters({
      baseSamples: [100, 101, 100],
      candidateSamples: [106, 107, 108],
      cleanupResult: { removed: true },
    });
    const exitB = await runGate({
      config,
      resolveBaseline: caseB.resolveBaseline,
      provisionBaseline: caseB.provisionBaseline,
      buildSide: caseB.buildSide,
      measureSide: caseB.measureSide,
      cleanup: caseB.cleanup,
      logger: caseB.logger,
    });
    assert.strictEqual(exitB, 1);
    assert.strictEqual(caseB.cleanupCount, 1);

    const caseC = createAdapters({
      baseSamples: [100, 101, 100],
      candidateSamples: [104, 103, 105],
      cleanupResult: { removed: false },
    });
    const exitC = await runGate({
      config,
      resolveBaseline: caseC.resolveBaseline,
      provisionBaseline: caseC.provisionBaseline,
      buildSide: caseC.buildSide,
      measureSide: caseC.measureSide,
      cleanup: caseC.cleanup,
      logger: caseC.logger,
    });
    assert.strictEqual(exitC, 3);

    const caseD = createAdapters({
      baseSamples: [100, 101, 100],
      candidateSamples: [106, 107, 108],
      cleanupResult: { removed: false },
    });
    const exitD = await runGate({
      config,
      resolveBaseline: caseD.resolveBaseline,
      provisionBaseline: caseD.provisionBaseline,
      buildSide: caseD.buildSide,
      measureSide: caseD.measureSide,
      cleanup: caseD.cleanup,
      logger: caseD.logger,
    });
    assert.strictEqual(exitD, 1);
    assert.ok(caseD.loggerLines.some((line) => line.includes("SUITE-PERF-CLEANUP-FAILED")));
  });
});
