import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { describe, it } from "node:test";
import {
  ContractReductionVerificationError,
  verifyContractReduction,
  verifyContractReductionLifecycle,
} from "../../scripts/verify-contract-obligations.js";
import {
  validateContractManifest,
  type ContractManifest,
} from "../contracts/dsl/manifest.js";
import {
  ReductionValidationError,
  hashContractReduction,
  validateContractReduction,
  validateMappingFile,
  type CaptureInput,
  type ContractReductionCapture,
} from "../contracts/dsl/reduction.js";
import type { NormalizedPilotReport } from "../../scripts/verify-contract-pilot-parity.js";
import { createScratchRoot } from "../support/repoRoot.js";

type InputName = keyof ContractReductionCapture["inputs"];

interface Fixture {
  root: string;
  certificatePath: string;
  certificate: ContractReductionCapture;
  write(relativePath: string, value: string): void;
  writeJson(relativePath: string, value: unknown): void;
}

function clone<T>(value: T): T {
  return JSON.parse(JSON.stringify(value));
}

function input(path: string, raw: string): CaptureInput {
  const bytes = Buffer.from(raw, "utf8");
  return {
    path,
    sha256: createHash("sha256").update(bytes).digest("hex"),
    bytes: bytes.length,
    raw,
  };
}

function json(value: unknown): string {
  return `${JSON.stringify(value)}\n`;
}

function call(order: number, name: string): NormalizedPilotReport["gitCalls"][number] {
  return {
    order,
    argv: ["git", name],
    stateId: `state-${name}`,
    outputId: `output-${name}`,
    key: `key-${name}`,
    status: 0,
    stdoutBytes: name.length,
    stderrBytes: 0,
    origin: "contract",
    builder: "synthetic",
  };
}

function step(
  id: string,
  sourceFile: string,
  evidence: string,
  sourceLine = 1,
): ContractManifest["contracts"][number]["steps"][number] {
  return {
    id,
    category: "asserted",
    source: { file: sourceFile, line: sourceLine, evidence },
    fixtureId: "fixture",
    parameters: [{ name: "value", role: "semantic", value: "same" }],
    facets: ["facet"],
    dependsOn: [],
    obligations: ["obligation"],
  };
}

function makeFixture(): Fixture {
  const root = createScratchRoot("reduction-verifier");
  const sourceFiles = [
    ["removed.test.ts", "removed source"],
    ["survivor.test.ts", "survivor source"],
    ["shared.test.ts", "shared source"],
    ["other.test.ts", "other source"],
  ] as const;
  for (const [path, text] of sourceFiles) {
    writeFileSync(join(root, path), `${text}\n`, "utf8");
  }

  const removed = {
    id: "removed-contract",
    source: { file: "removed.test.ts", test: "removed" },
    steps: [
      step("removed-step-1", "removed.test.ts", "removed source"),
      step("removed-step-2", "shared.test.ts", "shared source"),
    ],
  };
  const survivor = {
    id: "survivor-contract",
    source: { file: "survivor.test.ts", test: "survivor" },
    steps: [
      step("survivor-step-1", "survivor.test.ts", "survivor source"),
      step("survivor-step-2", "shared.test.ts", "shared source"),
      step("survivor-extra", "survivor.test.ts", "survivor source"),
    ],
  };
  const other = {
    id: "other-contract",
    source: { file: "other.test.ts", test: "other" },
    steps: [step("other-step", "other.test.ts", "other source")],
  };
  const manifest: ContractManifest = validateContractManifest({
    schemaVersion: 1,
    contracts: [removed, survivor, other],
  });
  const manifestRaw = json(manifest);

  const removedBaseline: NormalizedPilotReport = {
    testCounts: { total: 2, passed: 2, failed: 0, skipped: 0 },
    spawnCounts: { parent: 12, descendant: 12 },
    gitCalls: [call(0, "one"), call(1, "two")],
  };
  const survivorBaseline: NormalizedPilotReport = {
    testCounts: { total: 3, passed: 3, failed: 0, skipped: 0 },
    spawnCounts: { parent: 10, descendant: 10 },
    gitCalls: [
      call(0, "one"),
      call(1, "two"),
      call(2, "extra"),
    ],
  };
  const runnerRaw = json({ files: ["removed", "survivor", "other"] });
  const ledger = {
    laneSpawns: 12,
    files: {
      "removed.test.ts": { spawns: 2, tests: 1 },
      "survivor.test.ts": { spawns: 5, tests: 1 },
      "other.test.ts": { spawns: 5, tests: 1 },
    },
  };
  const perf = {
    contracts: {
      laneSpawnBaseline: 9,
      ceilingRaises: [{ spawns: 2 }],
      laneFileCount: 3,
    },
  };
  writeFileSync(join(root, "manifest.json"), manifestRaw, "utf8");
  writeFileSync(join(root, "removed-baseline.json"), json(removedBaseline), "utf8");
  writeFileSync(join(root, "survivor-baseline.json"), json(survivorBaseline), "utf8");
  writeFileSync(join(root, "runner.json"), runnerRaw, "utf8");
  writeFileSync(join(root, "ledger.json"), json(ledger), "utf8");
  writeFileSync(join(root, "perf.json"), json(perf), "utf8");

  const mapping = validateMappingFile({
    lifecycleId: "reduction-a",
    removedContractId: "removed-contract",
    survivorContractId: "survivor-contract",
    stepMappings: [
      { removed: "removed-step-1", survivor: "survivor-step-1" },
      { removed: "removed-step-2", survivor: "survivor-step-2" },
    ],
    exactMappings: [
      { removed: "removed-step-2", survivor: "survivor-step-2" },
    ],
    aliasMappings: [{
      removed: "removed-step-1",
      survivor: "survivor-step-1",
      field: "source",
      rationale: "The survivor is the reviewed source anchor.",
      reviewed: "human-reviewed",
    }],
    ledgerPath: "ledger.json",
    ledgerDelta: -2,
    perfPath: "perf.json",
    perfDelta: -2,
    predecessors: [],
    supersedes: [],
  });
  const certificate: ContractReductionCapture = {
    schemaVersion: 1,
    generatedAt: "2026-08-07T00:00:00.000Z",
    proof: {
      type: "exact-prefix/v1",
      lifecycleId: mapping.lifecycleId,
      capture: { path: "certificate.json", sha256: "0".repeat(64) },
      removedContractId: mapping.removedContractId,
      survivorContractId: mapping.survivorContractId,
      removedPrefix: {
        sourceStart: 0,
        targetStart: 0,
        length: removedBaseline.gitCalls.length,
        records: removedBaseline.gitCalls,
      },
      stepMappings: mapping.stepMappings,
      exactMappings: mapping.exactMappings,
      aliasMappings: mapping.aliasMappings,
      survivorExtras: ["survivor-extra"],
      afterIds: ["survivor-contract", "other-contract"],
      ledger: {
        path: mapping.ledgerPath,
        expected: 12,
        delta: mapping.ledgerDelta,
        post: 10,
      },
      perf: {
        path: mapping.perfPath,
        expected: 11,
        delta: mapping.perfDelta,
        post: 9,
      },
      predecessors: mapping.predecessors,
      supersedes: mapping.supersedes,
    },
    inputs: {
      manifest: input("manifest.json", manifestRaw),
      removedBaseline: input("removed-baseline.json", json(removedBaseline)),
      survivorBaseline: input("survivor-baseline.json", json(survivorBaseline)),
      runnerReport: input("runner.json", runnerRaw),
    },
    contract: removed,
    baselines: { removed: removedBaseline, survivor: survivorBaseline },
    runner: {
      parent: 11,
      descendant: 12,
      tests: 3,
      files: ["other.test.ts", "removed.test.ts", "survivor.test.ts"],
      unrecorded: 0,
    },
  };
  certificate.proof.capture.sha256 = hashContractReduction(certificate);
  const certificatePath = join(root, "certificate.json");
  writeFileSync(certificatePath, json(validateContractReduction(certificate)), "utf8");

  return {
    root,
    certificatePath,
    certificate,
    write(relativePath, value) {
      writeFileSync(join(root, relativePath), value, "utf8");
    },
    writeJson(relativePath, value) {
      writeFileSync(join(root, relativePath), json(value), "utf8");
    },
  };
}

function writeCertificate(fixture: Fixture, certificate: ContractReductionCapture): void {
  fixture.write("certificate.json", json(certificate));
}

function recompute(certificate: ContractReductionCapture): void {
  certificate.proof.capture.sha256 = hashContractReduction(certificate);
}

function replaceInput(
  fixture: Fixture,
  certificate: ContractReductionCapture,
  name: InputName,
  value: unknown,
): void {
  const path = certificate.inputs[name].path;
  const raw = json(value);
  fixture.write(path, raw);
  certificate.inputs[name] = input(path, raw);
}

function expectFailure(
  code: string,
  mutate: (fixture: Fixture, certificate: ContractReductionCapture) => void,
  options: { recompute?: boolean } = {},
): void {
  const fixture = makeFixture();
  const certificate = clone(fixture.certificate);
  mutate(fixture, certificate);
  if (options.recompute !== false) {
    recompute(certificate);
  }
  writeCertificate(fixture, certificate);
  const expectedClass = code.startsWith("REDUCTION_VERIFY_")
    ? ContractReductionVerificationError
    : ReductionValidationError;
  assert.throws(
    () => verifyContractReduction("certificate.json", fixture.root),
    (error: unknown) => {
      if (!(error instanceof expectedClass) || !("code" in error)) {
        return false;
      }
      return error.code === code;
    },
  );
}

function expectLifecycleFailure(
  code: string,
  claims: unknown[],
): void {
  assert.throws(
    () => verifyContractReductionLifecycle(claims),
    (error: unknown) => {
      if (!(error instanceof ContractReductionVerificationError) || !("code" in error)) {
        return false;
      }
      return error.code === code;
    },
  );
}

describe("generic contract reduction verifier", () => {
  it("accepts a certificate made from the mapping-file shape", () => {
    const fixture = makeFixture();
    assert.doesNotThrow(() => verifyContractReduction("certificate.json", fixture.root));
  });

  it("rejects a capture path mismatch and a missing certificate", () => {
    expectFailure("REDUCTION_VERIFY_CAPTURE_PATH", (_, certificate) => {
      certificate.proof.capture.path = "other-certificate.json";
    });

    const fixture = makeFixture();
    assert.throws(
      () => verifyContractReduction("missing-certificate.json", fixture.root),
      (error: unknown) =>
        error instanceof ContractReductionVerificationError
        && error.code === "REDUCTION_VERIFY_INPUT",
    );
  });

  it("rejects an unreadable certificate and unreadable retained input", () => {
    const fixture = makeFixture();
    fixture.write("certificate.json", "{");
    assert.throws(
      () => verifyContractReduction("certificate.json", fixture.root),
      (error: unknown) =>
        error instanceof ContractReductionVerificationError
        && error.code === "REDUCTION_VERIFY_INPUT",
    );

    expectFailure("REDUCTION_VERIFY_INPUT", (inputFixture, certificate) => {
      rmSync(join(inputFixture.root, certificate.proof.ledger.path), { force: true });
    });
  });

  it("rejects a changed capture hash", () => {
    expectFailure("REDUCTION_VERIFY_CAPTURE_HASH", (_, certificate) => {
      certificate.proof.capture.sha256 = "0".repeat(64);
    }, { recompute: false });
  });

  for (const name of [
    "manifest",
    "removedBaseline",
    "survivorBaseline",
    "runnerReport",
  ] as const) {
    it(`rejects a changed retained ${name} input`, () => {
      expectFailure("REDUCTION_VERIFY_INPUT", (fixture, certificate) => {
        fixture.write(certificate.inputs[name].path, `${certificate.inputs[name].raw}changed`);
      });
    });
  }

  it("rejects retained removed and survivor baseline mismatches", () => {
    expectFailure("REDUCTION_VERIFY_BASELINE", (fixture, certificate) => {
      const report = clone(certificate.baselines.removed);
      report.gitCalls[0].argv = ["git", "changed"];
      replaceInput(fixture, certificate, "removedBaseline", report);
    });
    expectFailure("REDUCTION_VERIFY_BASELINE", (fixture, certificate) => {
      const report = clone(certificate.baselines.survivor);
      report.gitCalls[0].argv = ["git", "changed"];
      replaceInput(fixture, certificate, "survivorBaseline", report);
    });
  });

  it("rejects non-zero exact-prefix starts and inconsistent length in the schema", () => {
    for (const field of ["sourceStart", "targetStart"] as const) {
      expectFailure("REDUCTION_INPUT", (_, certificate) => {
        Object.assign(certificate.proof.removedPrefix, { [field]: 1 });
      });
    }
    expectFailure("REDUCTION_INPUT", (_, certificate) => {
      certificate.proof.removedPrefix.length = 1;
    });
  });

  it("rejects a live survivor baseline shorter than the removed prefix", () => {
    expectFailure("REDUCTION_VERIFY_PREFIX_LENGTH", (fixture, certificate) => {
      const report = clone(certificate.baselines.survivor);
      report.gitCalls = [];
      certificate.baselines.survivor = report;
      replaceInput(fixture, certificate, "survivorBaseline", report);
    });
  });

  it("rejects prefix order at schema validation and every live record field", () => {
    expectFailure("REDUCTION_INPUT", (fixture, certificate) => {
      const report = clone(certificate.baselines.survivor);
      report.gitCalls[0].order = 1;
      certificate.baselines.survivor = report;
      replaceInput(fixture, certificate, "survivorBaseline", report);
    });
    const fields = [
      "argv",
      "stateId",
      "outputId",
      "key",
      "status",
      "stdoutBytes",
      "stderrBytes",
      "origin",
      "builder",
    ] as const;
    for (const field of fields) {
      it(`checks prefix ${field}`, () => {
        expectFailure(`REDUCTION_VERIFY_PREFIX_${field.replace(/[A-Z]/gu, (letter) => `_${letter}`).toUpperCase()}`, (fixture, certificate) => {
          const report = clone(certificate.baselines.survivor);
          const first = report.gitCalls[0];
          if (field === "argv") {
            first.argv = ["git", "changed"];
          } else if (field === "stdoutBytes" || field === "stderrBytes") {
            Object.assign(first, { [field]: Number(first[field]) + 1 });
          } else {
            Object.assign(first, { [field]: `${String(first[field])}-changed` });
          }
          certificate.baselines.survivor = report;
          replaceInput(fixture, certificate, "survivorBaseline", report);
        });
      });
    }
  });

  for (const [field, value] of [
    ["category", "setup"],
    ["fixtureId", "fixture-changed"],
    ["parameters", [{ name: "changed", role: "semantic", value: "same" }]],
    ["facets", ["changed-facet"]],
    ["obligations", ["changed-obligation"]],
    ["dependsOn", ["survivor-step-2"]],
  ] as const) {
    it(`checks semantic ${field}`, () => {
      expectFailure(`REDUCTION_VERIFY_SEMANTIC_${field.toUpperCase()}`, (fixture, certificate) => {
        const manifest = JSON.parse(certificate.inputs.manifest.raw) as ContractManifest;
        const changed = manifest.contracts[1].steps[0];
        Object.assign(changed, { [field]: clone(value) });
        replaceInput(fixture, certificate, "manifest", manifest);
      });
    });
  }

  it("checks semantic source, alias review, alias rationale, and exact inclusion", () => {
    expectFailure("REDUCTION_VERIFY_SEMANTIC_SOURCE", (_, certificate) => {
      certificate.proof.aliasMappings[0].field = "category";
    });
    expectFailure("REDUCTION_VERIFY_ALIAS", (_, certificate) => {
      certificate.proof.aliasMappings[0].survivor = "survivor-extra";
    });
    expectFailure("REDUCTION_VERIFY_ALIAS", (_, certificate) => {
      certificate.proof.aliasMappings.push(
        clone(certificate.proof.aliasMappings[0]),
      );
    });
    expectFailure("REDUCTION_INPUT", (_, certificate) => {
      Object.assign(certificate.proof.aliasMappings[0], { reviewed: "not-reviewed" });
    });
    expectFailure("REDUCTION_INPUT", (_, certificate) => {
      certificate.proof.aliasMappings[0].rationale = "";
    });
    expectFailure("REDUCTION_INPUT", (_, certificate) => {
      certificate.proof.exactMappings[0].survivor = "survivor-extra";
    });
  });

  it("checks a live exact mapping after alias exemptions", () => {
    expectFailure("REDUCTION_VERIFY_EXACT_MAPPING", (fixture, certificate) => {
      const manifest = JSON.parse(certificate.inputs.manifest.raw) as ContractManifest;
      manifest.contracts[1].steps[1].category = "setup";
      replaceInput(fixture, certificate, "manifest", manifest);
      certificate.proof.aliasMappings.push({
        removed: "removed-step-2",
        survivor: "survivor-step-2",
        field: "category",
        rationale: "The exact mapping is reviewed against the current contract.",
        reviewed: "human-reviewed",
      });
    });
  });

  it("checks source EOF and changed source line identity", () => {
    expectFailure("REDUCTION_VERIFY_SOURCE_RANGE", (fixture, certificate) => {
      const manifest = JSON.parse(certificate.inputs.manifest.raw) as ContractManifest;
      manifest.contracts[1].steps[1].source.line = 99;
      replaceInput(fixture, certificate, "manifest", manifest);
    });
    expectFailure("REDUCTION_VERIFY_SOURCE_IDENTITY", (fixture) => {
      fixture.write("shared.test.ts", "changed source\n");
    });
    expectFailure("REDUCTION_VERIFY_SOURCE_FILE", (fixture, certificate) => {
      const manifest = JSON.parse(certificate.inputs.manifest.raw) as ContractManifest;
      manifest.contracts[1].steps[1].source.file = "missing.test.ts";
      replaceInput(fixture, certificate, "manifest", manifest);
    });
  });

  it("checks after ids and the live arithmetic", () => {
    expectFailure("REDUCTION_VERIFY_AFTER_IDS", (_, certificate) => {
      certificate.proof.afterIds = ["other-contract", "survivor-contract"];
    });
    expectFailure("REDUCTION_VERIFY_LEDGER", (fixture) => {
      fixture.writeJson("ledger.json", {
        laneSpawns: 11,
        files: {
          "removed.test.ts": { spawns: 4, tests: 1 },
          "survivor.test.ts": { spawns: 3, tests: 1 },
          "other.test.ts": { spawns: 3, tests: 1 },
        },
      });
    });
    expectFailure("REDUCTION_VERIFY_LEDGER", (_, certificate) => {
      certificate.proof.ledger.expected = 13;
      certificate.proof.ledger.post = 11;
    });
    expectFailure("REDUCTION_VERIFY_LEDGER", (fixture) => {
      fixture.writeJson("ledger.json", {
        laneSpawns: 12,
        files: {
          "removed.test.ts": { spawns: 1, tests: 1 },
          "survivor.test.ts": { spawns: 6, tests: 1 },
          "other.test.ts": { spawns: 5, tests: 1 },
        },
      });
    });
    expectFailure("REDUCTION_VERIFY_PERF", (fixture) => {
      fixture.writeJson("perf.json", {
        contracts: {
          laneSpawnBaseline: 8,
          ceilingRaises: [{ spawns: 2 }],
          laneFileCount: 3,
        },
      });
    });
    expectFailure("REDUCTION_VERIFY_ARITHMETIC", (fixture) => {
      fixture.writeJson("ledger.json", {
        laneSpawns: 12,
        files: {
          "removed.test.ts": { spawns: "bad", tests: 1 },
          "survivor.test.ts": { spawns: 5, tests: 1 },
          "other.test.ts": { spawns: 5, tests: 1 },
        },
      });
    });
    expectFailure("REDUCTION_VERIFY_INPUT", (fixture) => {
      fixture.write("ledger.json", "{");
    });
    expectFailure("REDUCTION_VERIFY_PERF", (fixture) => {
      fixture.writeJson("perf.json", {
        contracts: {
          laneSpawnBaseline: 7,
          ceilingRaises: [{ spawns: 3 }],
          laneFileCount: 3,
        },
      });
    });
    expectFailure("REDUCTION_VERIFY_PERF", (fixture) => {
      fixture.writeJson("perf.json", {
        contracts: {
          laneSpawnBaseline: 9,
          ceilingRaises: [{ spawns: 2 }],
          laneFileCount: 2,
        },
      });
    });
    expectFailure("REDUCTION_VERIFY_PERF", (_, certificate) => {
      certificate.proof.perf.post = 10;
      certificate.proof.perf.expected = 12;
    });
  });

  it("checks parent, tests, files, and unrecorded post arithmetic", () => {
    expectFailure("REDUCTION_VERIFY_RUNNER", (_, certificate) => {
      certificate.runner.parent = 12;
    });
    expectFailure("REDUCTION_VERIFY_RUNNER", (_, certificate) => {
      certificate.runner.tests = 2;
    });
    expectFailure("REDUCTION_VERIFY_RUNNER", (_, certificate) => {
      certificate.runner.files = ["wrong.test.ts"];
    });
    expectFailure("REDUCTION_INPUT", (_, certificate) => {
      certificate.runner.files = [
        "survivor.test.ts",
        "removed.test.ts",
        "other.test.ts",
      ];
    });
    expectFailure("REDUCTION_VERIFY_RUNNER", (_, certificate) => {
      certificate.runner.unrecorded = 1;
    });
  });
});

describe("reduction lifecycle helpers", () => {
  it("rejects malformed lifecycle input", () => {
    expectLifecycleFailure("REDUCTION_VERIFY_LIFECYCLE_MALFORMED", [{}]);
  });

  it("rejects duplicate stable ids and orphan relations", () => {
    const base = makeFixture().certificate.proof;
    const duplicate = clone(base);
    expectLifecycleFailure("REDUCTION_VERIFY_LIFECYCLE_DUPLICATE_ID", [base, duplicate]);
    const orphanPredecessor = clone(base);
    orphanPredecessor.lifecycleId = "orphan-predecessor";
    orphanPredecessor.predecessors = ["missing"];
    expectLifecycleFailure("REDUCTION_VERIFY_LIFECYCLE_ORPHAN", [orphanPredecessor]);
    const orphanSupersedes = clone(base);
    orphanSupersedes.lifecycleId = "orphan-supersedes";
    orphanSupersedes.supersedes = ["missing"];
    expectLifecycleFailure("REDUCTION_VERIFY_LIFECYCLE_ORPHAN", [orphanSupersedes]);
  });

  it("rejects contradictory relations, cycles, and duplicate active ownership", () => {
    const a = clone(makeFixture().certificate.proof);
    const b = clone(a);
    a.lifecycleId = "a";
    b.lifecycleId = "b";
    a.predecessors = ["b"];
    a.supersedes = ["b"];
    expectLifecycleFailure("REDUCTION_VERIFY_LIFECYCLE_CONTRADICTION", [a, b]);

    const cycleA = clone(a);
    const cycleB = clone(b);
    cycleA.predecessors = ["b"];
    cycleA.supersedes = [];
    cycleB.predecessors = ["a"];
    cycleB.supersedes = [];
    expectLifecycleFailure("REDUCTION_VERIFY_LIFECYCLE_CYCLE", [cycleA, cycleB]);

    const ownerA = clone(a);
    const ownerB = clone(b);
    ownerA.predecessors = [];
    ownerA.supersedes = [];
    ownerB.predecessors = ["a"];
    ownerB.supersedes = [];
    expectLifecycleFailure("REDUCTION_VERIFY_LIFECYCLE_ACTIVE_OWNER", [ownerA, ownerB]);
  });

  it("allows B to supersede A over the same removed contract", () => {
    const a = clone(makeFixture().certificate.proof);
    const b = clone(a);
    a.lifecycleId = "a";
    a.supersedes = [];
    b.lifecycleId = "b";
    b.supersedes = ["a"];
    assert.doesNotThrow(() => verifyContractReductionLifecycle([a, b]));
  });
});
