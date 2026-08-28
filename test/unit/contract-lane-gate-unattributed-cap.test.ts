import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { readFileSync } from "node:fs";
import { runtimeTypeName } from "../../src/domain/runtime-type.js";

import { evaluateLaneGate } from "../../scripts/contract-lane-gate.mjs";
import type { LaneGateReport } from "../../scripts/contract-lane-gate.mjs";

const materializeFile = "test/contracts/materialize/materialize-eol.test.ts";

function gitCall(argv: string[], builder: string | null) {
  return {
    argv, builder, status: 0, origin: "direct", repo: "r1", stateId: "empty",
    outputId: "o1", key: `k-${argv.join("-")}`, stdoutBytes: 0, stderrBytes: 0, ms: 1,
  };
}

function reportWithCalls(gitCalls: ReturnType<typeof gitCall>[]) {
  return {
    files: [{ file: materializeFile, code: 0, fail: 0, gitSpawns: gitCalls.length, gitCalls }],
  };
}

describe("contract lane gate unattributed cap", () => {
  it("A unattributedCap 2 accepts a group with 2 unattributed constructive calls", () => {
    const report = {
      files: [
        {
          file: "test/contracts/materialize/materialize-eol.test.ts",
          code: 0,
          fail: 0,
          gitSpawns: 3,
          gitCalls: [
            { argv: ["init", "-q"], builder: null, status: 0, origin: "direct", repo: "r1", stateId: "empty", outputId: "o1", key: "k1", stdoutBytes: 0, stderrBytes: 0, ms: 1 },
            { argv: ["add", "f.txt"], builder: null, status: 0, origin: "direct", repo: "r1", stateId: "empty", outputId: "o2", key: "k2", stdoutBytes: 0, stderrBytes: 0, ms: 1 },
            { argv: ["status", "--porcelain"], builder: null, status: 0, origin: "direct", repo: "r1", stateId: "empty", outputId: "o3", key: "k3", stdoutBytes: 0, stderrBytes: 0, ms: 1 },
          ],
        },
      ],
    };
    const result = evaluateLaneGate(/* SAFETY: asserted as LaneGateReport. */ report as LaneGateReport, { max: 910, group: { builderScope: [materializeFile], spawnCap: 300, unattributedCap: 2 } });

    assert.equal(result.kind, "accept");
  });

  it("B unattributedCap 1 rejects the same report and names the file and the count", () => {
    const report = reportWithCalls([gitCall(["init", "-q"], null), gitCall(["add", "f.txt"], null), gitCall(["status", "--porcelain"], null)]);
    const result = evaluateLaneGate(/* SAFETY: asserted as LaneGateReport. */ report as LaneGateReport, { max: 910, group: { builderScope: [materializeFile], spawnCap: 300, unattributedCap: 1 } });

    assert.equal(result.kind, "reject");
    assert.ok(result.diagnostic.includes(materializeFile));
    assert.ok(result.diagnostic.includes("2"));
  });

  it("C requireAttribution true with no unattributedCap still means cap 0", () => {
    const report = reportWithCalls([gitCall(["init", "-q"], null), gitCall(["add", "f.txt"], null), gitCall(["status", "--porcelain"], null)]);
    const result = evaluateLaneGate(/* SAFETY: asserted as LaneGateReport. */ report as LaneGateReport, { max: 910, group: { builderScope: [materializeFile], requireAttribution: true } });

    assert.equal(result.kind, "reject");
  });

  it("D an attributed call is never counted against the cap", () => {
    const report = reportWithCalls([gitCall(["init", "-q"], "real-root-default"), gitCall(["add", "f.txt"], "real-root-default"), gitCall(["status", "--porcelain"], "real-root-default")]);
    const result = evaluateLaneGate(/* SAFETY: asserted as LaneGateReport. */ report as LaneGateReport, { max: 910, group: { builderScope: [materializeFile], unattributedCap: 0 } });

    assert.equal(result.kind, "accept");
  });

  it("E observation verbs are never counted against the cap", () => {
    const report = reportWithCalls([gitCall(["status", "--porcelain"], null), gitCall(["rev-parse", "HEAD"], null)]);
    const result = evaluateLaneGate(/* SAFETY: asserted as LaneGateReport. */ report as LaneGateReport, { max: 910, group: { builderScope: [materializeFile], unattributedCap: 0 } });

    assert.equal(result.kind, "accept");
  });

  it("F builder-groups.json declares a numeric unattributedCap for bare-init", () => {
    const parsed = JSON.parse(readFileSync(new URL("../contracts/builder-groups.json", import.meta.url), "utf8"));

    assert.equal(runtimeTypeName(parsed.groups["bare-init"].unattributedCap), "number");
  });
});
