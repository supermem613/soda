import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import path from "node:path";
import { pathToFileURL } from "node:url";

const {
  decideRegression,
  minSample,
  parseElapsedMs,
  resolveGateConfig,
  selectEntryForCwd,
} = await import(pathToFileURL(path.resolve("scripts", "perf-gate.mjs")).href);

describe("perf gate helpers", () => {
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
      runs: 3,
      warmups: 1,
      tolerance: 1.05,
      concurrency: 8,
    });
    assert.deepStrictEqual(
      resolveGateConfig(["--base", "HEAD~1", "--runs", "2", "--warmups", "0", "--tolerance", "1.10", "--concurrency", "4"]),
      {
        base: "HEAD~1",
        runs: 2,
        warmups: 0,
        tolerance: 1.10,
        concurrency: 4,
      }
    );
  });
});
