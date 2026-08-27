import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { runtimeTypeName } from "../../src/domain/runtime-type.js";

import { evaluateLaneGate } from "../../scripts/contract-lane-gate.mjs";
import type { LaneGateOptions, LaneGateReport } from "../../scripts/contract-lane-gate.mjs";

function expectRejected(report: LaneGateReport, options: LaneGateOptions) {
  const verdict = evaluateLaneGate(report, options);

  assert.equal(verdict.kind, "reject");
  assert.equal(runtimeTypeName(verdict.diagnostic), "string");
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

  it("contract lane gate rejects a group whose declared file has unattributed setup calls", () => {
    const report = {
      files: [
        {
          file: "test/contracts/group-alpha.test.ts",
          fail: 0,
          code: 0,
          gitSpawns: 2,
          gitCalls: [
            { argv: ["init"], builder: null },
            { argv: ["add", "."], builder: null },
          ],
        },
      ],
    };
    const options = {
      max: 8,
      group: {
        builderScope: ["test/contracts/group-alpha.test.ts"],
        spawnCap: 2,
        requireAttribution: true,
      },
    };
    const verdict = evaluateLaneGate(/* SAFETY: asserted as LaneGateReport. */ report as LaneGateReport, options);

    assert.equal(verdict.kind, "reject");
    assert.ok(verdict.diagnostic.includes("test/contracts/group-alpha.test.ts"));
    assert.ok(verdict.diagnostic.includes("2"));
  });

  it("contract lane gate accepts a group whose declared files have attributed setup calls", () => {
    const report = {
      files: [
        {
          file: "test/contracts/group-alpha.test.ts",
          fail: 0,
          code: 0,
          gitSpawns: 1,
          gitCalls: [{ argv: ["init"], builder: "builder-alpha" }],
        },
      ],
    };
    const options = {
      max: 8,
      group: {
        builderScope: ["test/contracts/group-alpha.test.ts"],
        spawnCap: 1,
        requireAttribution: true,
      },
    };
    const verdict = evaluateLaneGate(/* SAFETY: asserted as LaneGateReport. */ report as LaneGateReport, options);

    assert.equal(verdict.kind, "accept");
  });

  it("contract lane gate accepts observation calls outside a builder", () => {
    const report = {
      files: [
        {
          file: "test/contracts/group-alpha.test.ts",
          fail: 0,
          code: 0,
          gitSpawns: 1,
          gitCalls: [{ argv: ["status"], builder: null }],
        },
      ],
    };
    const options = {
      max: 8,
      group: {
        builderScope: ["test/contracts/group-alpha.test.ts"],
        spawnCap: 1,
        requireAttribution: true,
      },
    };
    const verdict = evaluateLaneGate(/* SAFETY: asserted as LaneGateReport. */ report as LaneGateReport, options);

    assert.equal(verdict.kind, "accept");
  });

  it("contract lane gate rejects a group whose total spawn count exceeds its cap", () => {
    const report = {
      files: [
        {
          file: "test/contracts/group-alpha.test.ts",
          fail: 0,
          code: 0,
          gitSpawns: 2,
          gitCalls: [
            { argv: ["init"], builder: "builder-alpha" },
            { argv: ["config", "user.name", "alpha"], builder: "builder-alpha" },
          ],
        },
      ],
    };
    const options = {
      max: 8,
      group: {
        builderScope: ["test/contracts/group-alpha.test.ts"],
        spawnCap: 1,
        requireAttribution: true,
      },
    };
    const verdict = evaluateLaneGate(/* SAFETY: asserted as LaneGateReport. */ report as LaneGateReport, options);

    assert.equal(verdict.kind, "reject");
    assert.ok(verdict.diagnostic.includes("2"));
    assert.ok(verdict.diagnostic.includes("1"));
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
