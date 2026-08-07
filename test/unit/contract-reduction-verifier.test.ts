import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { describe, it } from "node:test";
import {
  ContractReductionVerificationError,
  reductionSemanticHistory,
  reductionVerificationFrontier,
  verifyContractReduction,
  verifyContractReductionLifecycle,
  verifyRetainedReductionSemantics,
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
import {
  createScratchRoot,
  getRepositoryRoot,
} from "../support/repoRoot.js";
import { runNodeSync } from "../support/childProcess.js";

const repositoryRoot = getRepositoryRoot();
const tsxImport = pathToFileURL(
  resolve(repositoryRoot, "node_modules/tsx/dist/loader.mjs"),
).href;
const verifierPath = resolve(
  repositoryRoot,
  "scripts/verify-contract-obligations.ts",
);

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
  removed.steps[0].fixtureId = "removed-fixture";
  removed.steps[0].facets = ["removed-facet"];
  removed.steps[0].obligations = ["removed-obligation"];
  removed.steps[1].dependsOn = ["removed-step-1"];
  removed.steps[1].facets = ["removed-second-facet"];
  removed.steps[1].obligations = ["removed-second-obligation"];
  const survivor = {
    id: "survivor-contract",
    source: { file: "survivor.test.ts", test: "survivor" },
    steps: [
      step("survivor-step-1", "survivor.test.ts", "survivor source"),
      step("survivor-step-2", "shared.test.ts", "shared source"),
      step("survivor-extra", "survivor.test.ts", "survivor source"),
    ],
  };
  survivor.steps[0].fixtureId = "survivor-fixture";
  survivor.steps[0].facets = ["survivor-facet"];
  survivor.steps[0].obligations = ["survivor-obligation"];
  survivor.steps[1].dependsOn = ["survivor-step-1"];
  survivor.steps[1].facets = ["survivor-second-facet"];
  survivor.steps[1].obligations = ["survivor-second-obligation"];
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
    exactMappings: [],
    aliasMappings: [],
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
        tests: {
          expected: 3,
          delta: -1,
          post: 2,
        },
        files: {
          expected: 3,
          delta: -1,
          post: 2,
        },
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

function transitionToPostState(fixture: Fixture): void {
  const manifest = JSON.parse(
    fixture.certificate.inputs.manifest.raw,
  ) as ContractManifest;
  const removed = manifest.contracts.find(
    (contract) => contract.id === fixture.certificate.proof.removedContractId,
  );
  const survivor = manifest.contracts.find(
    (contract) => contract.id === fixture.certificate.proof.survivorContractId,
  );
  assert.ok(removed, "removed fixture contract should exist before post transition");
  assert.ok(survivor, "survivor fixture contract should exist before post transition");
  for (const mapping of fixture.certificate.proof.stepMappings) {
    const removedStep = removed.steps.find((step) => step.id === mapping.removed);
    const survivorStep = survivor.steps.find((step) => step.id === mapping.survivor);
    assert.ok(removedStep, `removed fixture step ${mapping.removed} should exist`);
    assert.ok(survivorStep, `survivor fixture step ${mapping.survivor} should exist`);
    survivorStep.facets = [...new Set([...survivorStep.facets, ...removedStep.facets])].sort();
    survivorStep.obligations = [...new Set([...survivorStep.obligations, ...removedStep.obligations])].sort();
  }
  manifest.contracts = manifest.contracts.filter(
    (contract) => contract.id !== fixture.certificate.proof.removedContractId,
  );
  fixture.write(fixture.certificate.inputs.manifest.path, json(manifest));
  fixture.writeJson("ledger.json", {
    laneSpawns: 10,
    files: {
      "survivor.test.ts": { spawns: 5, tests: 1 },
      "other.test.ts": { spawns: 5, tests: 1 },
    },
  });
  fixture.writeJson("perf.json", {
    contracts: {
      laneSpawnBaseline: 9,
      ceilingRaises: [],
      laneFileCount: 2,
    },
  });
  rmSync(join(fixture.root, "removed.test.ts"), { force: true });
}

function readLiveManifest(fixture: Fixture): ContractManifest {
  return JSON.parse(
    readFileSync(
      join(fixture.root, fixture.certificate.inputs.manifest.path),
      "utf8",
    ),
  ) as ContractManifest;
}

function writeDiscoveredCertificate(fixture: Fixture): string {
  const certificate = clone(fixture.certificate);
  const path = "test/contracts/dsl/reductions/reduction.capture.json";
  certificate.proof.capture.path = path;
  recompute(certificate);
  mkdirSync(join(fixture.root, "test", "contracts", "dsl", "reductions"), {
    recursive: true,
  });
  fixture.write(path, json(certificate));
  return path;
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
      expectFailure(
        name === "manifest"
          ? "REDUCTION_VERIFY_MANIFEST"
          : "REDUCTION_VERIFY_INPUT",
        (fixture, certificate) => {
          fixture.write(certificate.inputs[name].path, `${certificate.inputs[name].raw}changed`);
        },
      );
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
    ["parameters", [{ name: "changed", role: "semantic", value: "same" }]],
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

  it("binds source relocation and fixture identity to the captured survivor", () => {
    const sourceFixture = makeFixture();
    transitionToPostState(sourceFixture);
    const sourceManifest = JSON.parse(
      sourceFixture.certificate.inputs.manifest.raw,
    ) as ContractManifest;
    sourceManifest.contracts = sourceManifest.contracts.filter(
      (contract) => contract.id !== sourceFixture.certificate.proof.removedContractId,
    );
    sourceManifest.contracts[0].steps[0].source = {
      file: "other.test.ts",
      line: 1,
      evidence: "other source",
    };
    sourceFixture.write(
      sourceFixture.certificate.inputs.manifest.path,
      json(sourceManifest),
    );
    assert.throws(
      () => verifyContractReduction("certificate.json", sourceFixture.root),
      (error: unknown) =>
        error instanceof ContractReductionVerificationError
        && error.code === "REDUCTION_VERIFY_SEMANTIC_SOURCE",
    );

    const fixtureFixture = makeFixture();
    transitionToPostState(fixtureFixture);
    const fixtureManifest = JSON.parse(
      fixtureFixture.certificate.inputs.manifest.raw,
    ) as ContractManifest;
    fixtureManifest.contracts = fixtureManifest.contracts.filter(
      (contract) => contract.id !== fixtureFixture.certificate.proof.removedContractId,
    );
    fixtureManifest.contracts[0].steps[0].fixtureId = "relocated-fixture";
    fixtureFixture.write(
      fixtureFixture.certificate.inputs.manifest.path,
      json(fixtureManifest),
    );
    assert.throws(
      () => verifyContractReduction("certificate.json", fixtureFixture.root),
      (error: unknown) =>
        error instanceof ContractReductionVerificationError
        && error.code === "REDUCTION_VERIFY_SEMANTIC_FIXTUREID",
    );
  });

  it("checks alias review, alias rationale, and exact inclusion", () => {
    expectFailure("REDUCTION_VERIFY_ALIAS", (_, certificate) => {
      certificate.proof.aliasMappings.push({
        removed: "removed-step-1",
        survivor: "survivor-extra",
        field: "facets",
        rationale: "The survivor is the reviewed source anchor.",
        reviewed: "human-reviewed",
      });
    });
    expectFailure("REDUCTION_VERIFY_ALIAS", (_, certificate) => {
      const alias = {
        removed: "removed-step-1",
        survivor: "survivor-step-1",
        field: "facets" as const,
        rationale: "The survivor facet is a reviewed alias.",
        reviewed: "human-reviewed" as const,
      };
      certificate.proof.aliasMappings.push(alias, clone(alias));
    });
    expectFailure("REDUCTION_INPUT", (_, certificate) => {
      certificate.proof.aliasMappings.push({
        removed: "removed-step-1",
        survivor: "survivor-step-1",
        field: "facets",
        rationale: "The survivor facet is a reviewed alias.",
        reviewed: "not-reviewed" as never,
      });
    });
    expectFailure("REDUCTION_INPUT", (_, certificate) => {
      certificate.proof.aliasMappings.push({
        removed: "removed-step-1",
        survivor: "survivor-step-1",
        field: "facets",
        rationale: "",
        reviewed: "human-reviewed",
      });
    });
    expectFailure("REDUCTION_INPUT", (_, certificate) => {
      certificate.proof.aliasMappings.push({
        removed: "removed-step-1",
        survivor: "survivor-step-1",
        field: "source" as never,
        rationale: "Source is not aliasable.",
        reviewed: "human-reviewed",
      });
    });
    expectFailure("REDUCTION_INPUT", (_, certificate) => {
      certificate.proof.aliasMappings.push({
        removed: "removed-step-1",
        survivor: "survivor-step-1",
        field: "fixtureId" as never,
        rationale: "Fixture ids are not aliasable.",
        reviewed: "human-reviewed",
      });
    });
    expectFailure("REDUCTION_INPUT", (_, certificate) => {
      certificate.proof.aliasMappings.push({
        removed: "removed-step-1",
        survivor: "survivor-step-1",
        field: "dependsOn" as never,
        rationale: "Dependencies are not aliasable.",
        reviewed: "human-reviewed",
      });
    });
    expectFailure("REDUCTION_INPUT", (_, certificate) => {
      certificate.proof.exactMappings.push({ removed: "removed-step-1", survivor: "survivor-extra" });
    });
  });

  it("checks a live exact mapping", () => {
    const fixture = makeFixture();
    const certificate = fixture.certificate;
    certificate.proof.exactMappings.push({
      removed: "removed-step-2",
      survivor: "survivor-step-2",
    });
    const manifest = JSON.parse(certificate.inputs.manifest.raw) as ContractManifest;
    manifest.contracts[0].steps[1].facets = clone(
      manifest.contracts[1].steps[1].facets,
    );
    manifest.contracts[0].steps[1].obligations = clone(
      manifest.contracts[1].steps[1].obligations,
    );
    certificate.contract.steps[1] = clone(manifest.contracts[0].steps[1]);
    replaceInput(fixture, certificate, "manifest", manifest);
    recompute(certificate);
    writeCertificate(fixture, certificate);
    assert.doesNotThrow(() =>
      verifyContractReduction("certificate.json", fixture.root)
    );
    transitionToPostState(fixture);
    assert.doesNotThrow(() =>
      verifyContractReduction("certificate.json", fixture.root)
    );

    expectFailure("REDUCTION_VERIFY_EXACT_MAPPING", (fixture, certificate) => {
      certificate.proof.exactMappings.push({
        removed: "removed-step-2",
        survivor: "survivor-step-2",
      });
      const manifest = JSON.parse(certificate.inputs.manifest.raw) as ContractManifest;
      manifest.contracts[0].steps[1].obligations = clone(
        manifest.contracts[1].steps[1].obligations,
      );
      manifest.contracts[0].steps[1].facets = ["exact-only"];
      certificate.contract.steps[1] = clone(manifest.contracts[0].steps[1]);
      replaceInput(fixture, certificate, "manifest", manifest);
    });
  });

  it("checks mapped dependency equality and rejects dependency drift", () => {
    const missing = makeFixture();
    transitionToPostState(missing);
    const missingManifest = readLiveManifest(missing);
    missingManifest.contracts[0].steps[1].dependsOn = [];
    missing.write(
      missing.certificate.inputs.manifest.path,
      json(missingManifest),
    );
    assert.throws(
      () => verifyContractReduction("certificate.json", missing.root),
      (error: unknown) =>
        error instanceof ContractReductionVerificationError
        && error.code === "REDUCTION_VERIFY_SEMANTIC_DEPENDSON",
    );

    const fabricated = makeFixture();
    transitionToPostState(fabricated);
    const fabricatedManifest = readLiveManifest(fabricated);
    fabricatedManifest.contracts[0].steps[1].dependsOn = [
      "survivor-step-1",
      "survivor-extra",
    ];
    fabricated.write(
      fabricated.certificate.inputs.manifest.path,
      json(fabricatedManifest),
    );
    assert.throws(
      () => verifyContractReduction("certificate.json", fabricated.root),
      (error: unknown) =>
        error instanceof ContractReductionVerificationError
        && error.code === "REDUCTION_VERIFY_SEMANTIC_DEPENDSON",
    );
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

  it("accepts the post-reduction standing state without the removed source file", () => {
    const fixture = makeFixture();
    transitionToPostState(fixture);
    assert.doesNotThrow(() => verifyContractReduction("certificate.json", fixture.root));
  });

  it("rejects post-reduction manifest, semantic, ledger, and runner mutations", () => {
    const fixture = makeFixture();
    transitionToPostState(fixture);
    const manifest = readLiveManifest(fixture);
    manifest.contracts[0].steps[0].category = "setup";
    fixture.write(fixture.certificate.inputs.manifest.path, json(manifest));
    assert.throws(
      () => verifyContractReduction("certificate.json", fixture.root),
      (error: unknown) =>
        error instanceof ContractReductionVerificationError
        && error.code === "REDUCTION_VERIFY_SEMANTIC_CATEGORY",
    );

    const extraFixture = makeFixture();
    transitionToPostState(extraFixture);
    const extraManifest = readLiveManifest(extraFixture);
    extraManifest.contracts[0].steps[2].obligations = ["changed-extra"];
    extraFixture.write(
      extraFixture.certificate.inputs.manifest.path,
      json(extraManifest),
    );
    assert.throws(
      () => verifyContractReduction("certificate.json", extraFixture.root),
      (error: unknown) =>
        error instanceof ContractReductionVerificationError
        && error.code === "REDUCTION_VERIFY_SURVIVOR_EXTRA",
    );

    const addedStepFixture = makeFixture();
    transitionToPostState(addedStepFixture);
    const addedStepManifest = readLiveManifest(addedStepFixture);
    addedStepManifest.contracts[0].steps.push(
      step("unexpected-step", "survivor.test.ts", "survivor source"),
    );
    addedStepFixture.write(
      addedStepFixture.certificate.inputs.manifest.path,
      json(addedStepManifest),
    );
    assert.throws(
      () => verifyContractReduction("certificate.json", addedStepFixture.root),
      (error: unknown) =>
        error instanceof ContractReductionVerificationError
        && error.code === "REDUCTION_VERIFY_SURVIVOR_EXTRA",
    );

    for (const [field, value] of [
      ["facets", ["survivor-facet"]],
      ["obligations", ["survivor-obligation"]],
    ] as const) {
      const lossFixture = makeFixture();
      transitionToPostState(lossFixture);
      const lossManifest = readLiveManifest(lossFixture);
      Object.assign(lossManifest.contracts[0].steps[0], { [field]: clone(value) });
      lossFixture.write(
        lossFixture.certificate.inputs.manifest.path,
        json(lossManifest),
      );
      assert.throws(
        () => verifyContractReduction("certificate.json", lossFixture.root),
        (error: unknown) =>
          error instanceof ContractReductionVerificationError
          && error.code === `REDUCTION_VERIFY_SEMANTIC_${field.toUpperCase()}`,
      );

      const fabricationFixture = makeFixture();
      transitionToPostState(fabricationFixture);
      const fabricationManifest = readLiveManifest(fabricationFixture);
      fabricationManifest.contracts[0].steps[0][field].push(`fabricated-${field}`);
      fabricationFixture.write(
        fabricationFixture.certificate.inputs.manifest.path,
        json(fabricationManifest),
      );
      assert.throws(
        () => verifyContractReduction("certificate.json", fabricationFixture.root),
        (error: unknown) =>
          error instanceof ContractReductionVerificationError
          && error.code === `REDUCTION_VERIFY_SEMANTIC_${field.toUpperCase()}`,
      );
    }

    const postFixture = makeFixture();
    transitionToPostState(postFixture);
    postFixture.writeJson("ledger.json", {
      laneSpawns: 11,
      files: {
        "survivor.test.ts": { spawns: 6, tests: 1 },
        "other.test.ts": { spawns: 5, tests: 1 },
      },
    });
    assert.throws(
      () => verifyContractReduction("certificate.json", postFixture.root),
      (error: unknown) =>
        error instanceof ContractReductionVerificationError
        && error.code === "REDUCTION_VERIFY_LEDGER",
    );

    const fileIdentityFixture = makeFixture();
    transitionToPostState(fileIdentityFixture);
    fileIdentityFixture.writeJson("ledger.json", {
      laneSpawns: 10,
      files: {
        "survivor.test.ts": { spawns: 5, tests: 1 },
        "replacement.test.ts": { spawns: 5, tests: 1 },
      },
    });
    assert.throws(
      () => verifyContractReduction("certificate.json", fileIdentityFixture.root),
      (error: unknown) =>
        error instanceof ContractReductionVerificationError
        && error.code === "REDUCTION_VERIFY_RUNNER",
    );

    const runnerFixture = makeFixture();
    transitionToPostState(runnerFixture);
    const certificate = clone(runnerFixture.certificate);
    certificate.runner.tests = 2;
    recompute(certificate);
    writeCertificate(runnerFixture, certificate);
    assert.throws(
      () => verifyContractReduction("certificate.json", runnerFixture.root),
      (error: unknown) =>
        error instanceof ContractReductionVerificationError
        && error.code === "REDUCTION_VERIFY_RUNNER",
    );

    const baselineFixture = makeFixture();
    transitionToPostState(baselineFixture);
    baselineFixture.write(
      baselineFixture.certificate.inputs.survivorBaseline.path,
      "{}\n",
    );
    assert.throws(
      () => verifyContractReduction("certificate.json", baselineFixture.root),
      (error: unknown) =>
        error instanceof ContractReductionVerificationError
        && error.code === "REDUCTION_VERIFY_INPUT",
    );

    const manifestFixture = makeFixture();
    transitionToPostState(manifestFixture);
    const badManifest = readLiveManifest(manifestFixture);
    badManifest.contracts = badManifest.contracts.filter(
      (contract) => contract.id !== manifestFixture.certificate.proof.survivorContractId,
    );
    manifestFixture.write(
      manifestFixture.certificate.inputs.manifest.path,
      json(badManifest),
    );
    assert.throws(
      () => verifyContractReduction("certificate.json", manifestFixture.root),
      (error: unknown) =>
        error instanceof ContractReductionVerificationError
        && error.code === "REDUCTION_VERIFY_POST_STATE",
    );
  });

  it("runs direct and standing reduction CLI modes from the real root", () => {
    const fixture = makeFixture();
    const direct = runNodeSync(
      [
        "--import",
        tsxImport,
        verifierPath,
        "--reduction",
        "certificate.json",
      ],
      fixture.root,
    );
    assert.equal(direct.status, 0, direct.stderr);

    const unsafe = runNodeSync(
      [
        "--import",
        tsxImport,
        verifierPath,
        "--reduction",
        join(fixture.root, "certificate.json"),
      ],
      fixture.root,
    );
    assert.notEqual(unsafe.status, 0);
    assert.match(unsafe.stderr, /REDUCTION_VERIFY_CAPTURE_PATH/);

    const discoveredPath = writeDiscoveredCertificate(fixture);
    mkdirSync(join(fixture.root, "test", "contracts"), { recursive: true });
    fixture.write(
      "test/contracts/fixture.manifest.json",
      fixture.certificate.inputs.manifest.raw,
    );
    const standing = runNodeSync(
      [
        "--import",
        tsxImport,
        verifierPath,
        "--all",
        "--require-contract-files",
      ],
      fixture.root,
    );
    assert.equal(standing.status, 0, standing.stderr);

    const legacy = clone(fixture.certificate);
    legacy.proof.capture.path = discoveredPath;
    legacy.proof.lifecycleId = "legacy-bad";
    legacy.proof.capture.sha256 = "0".repeat(64);
    fixture.write(discoveredPath, json(legacy));
    const allOnly = runNodeSync(
      ["--import", tsxImport, verifierPath, "--all"],
      fixture.root,
    );
    assert.notEqual(allOnly.status, 0);
    assert.match(allOnly.stderr, /REDUCTION_VERIFY_CAPTURE_HASH/);
    const standingFailure = runNodeSync(
      [
        "--import",
        tsxImport,
        verifierPath,
        "--all",
        "--require-contract-files",
      ],
      fixture.root,
    );
    assert.notEqual(standingFailure.status, 0);
    assert.match(standingFailure.stderr, /REDUCTION_VERIFY_CAPTURE_HASH/);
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

  it("verifies only the terminal lifecycle frontier", () => {
    const first = makeFixture().certificate.proof;
    const second = clone(first);
    second.lifecycleId = "reduction-b";
    second.removedContractId = "removed-contract-b";
    second.predecessors = [first.lifecycleId];
    assert.deepEqual(
      reductionVerificationFrontier([first, second]),
      ["reduction-b"],
    );
    assert.deepEqual(
      reductionSemanticHistory([first, second]),
      [first.lifecycleId],
    );

    const historical = makeFixture();
    transitionToPostState(historical);
    const certificate = clone(historical.certificate);
    const survivor = clone(certificate.baselines.survivor);
    survivor.gitCalls[0].argv = ["git", "changed-prefix"];
    certificate.baselines.survivor = survivor;
    replaceInput(historical, certificate, "survivorBaseline", survivor);
    recompute(certificate);
    writeCertificate(historical, certificate);
    assert.throws(
      () => verifyRetainedReductionSemantics("certificate.json", historical.root),
      (error: unknown) =>
        error instanceof ContractReductionVerificationError
        && error.code === "REDUCTION_VERIFY_PREFIX_RECORD",
    );
  });
});
