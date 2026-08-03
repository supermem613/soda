import { describe, it } from "node:test";
import { strict as assert } from "node:assert";

import { evaluateLaneGate } from "../../scripts/contract-lane-gate.mjs";
import type { LaneGateOptions, LaneGateReport } from "../../scripts/contract-lane-gate.mjs";

function expectRejected(report: LaneGateReport, options: LaneGateOptions) {
  const verdict = evaluateLaneGate(report, options);

  assert.equal(verdict.kind, "reject");
  assert.equal(typeof verdict.diagnostic, "string");
  assert.ok(verdict.diagnostic.length > 0);
}

describe("contract lane gate", () => {
  it("contract lane gate rejects a report whose totalCalls exceed the declared max", () => {
    const report = {
      summary: { totalCalls: 9 },
      tests: [],
    };
    const options = { max: 8 };
    const verdict = evaluateLaneGate(report, options);

    assert.equal(verdict.kind, "reject");
    assert.ok(verdict.diagnostic.includes("9"));
    assert.ok(verdict.diagnostic.includes("8"));
  });

  it("contract lane gate accepts a report whose totalCalls are at or below the declared max", () => {
    const report = {
      summary: { totalCalls: 8 },
      tests: [],
    };
    const options = { max: 8 };
    const verdict = evaluateLaneGate(report, options);

    assert.equal(verdict.kind, "accept");
  });

  it("contract lane gate rejects a report with unrecorded spawns", () => {
    const report = {
      summary: { totalCalls: 1, unrecordedSpawns: 1 },
      tests: [],
    };
    const options = { max: 8 };

    expectRejected(report, options);
  });

  it("contract lane gate rejects a group with setup calls outside the sanctioned builder scope", () => {
    const report = {
      summary: { totalCalls: 1 },
      groups: [
        {
          name: "alpha",
          declaredFiles: ["src/example.ts"],
          setupCalls: [{ file: "src/other.ts", count: 2 }],
        },
      ],
      tests: [],
    };
    const options = { max: 8, group: { builderScope: ["src/example.ts"] } };
    const verdict = evaluateLaneGate(report, options);

    assert.equal(verdict.kind, "reject");
    assert.ok(verdict.diagnostic.includes("src/other.ts"));
    assert.ok(verdict.diagnostic.includes("2"));
  });

  it("contract lane gate rejects a report with any failing test", () => {
    const report = {
      summary: { totalCalls: 1 },
      tests: [{ name: "alpha", status: "fail" }],
    };
    const options = { max: 8 };

    expectRejected(report, options);
  });
});
