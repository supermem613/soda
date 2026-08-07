import { strict as assert } from "node:assert";
import { createHash } from "node:crypto";
import {
  mkdirSync,
  readFileSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { describe, it } from "node:test";
import path from "node:path";
import { captureContractReduction } from "../../scripts/capture-contract-reduction.js";
import {
  ALIAS_REVIEW,
  MAPPING_FILE_KEYS,
  validateContractReduction,
  validateExactPrefixProof,
  validateMappingFile,
} from "../contracts/dsl/reduction.js";
import type { ContractManifestContract } from "../contracts/dsl/manifest.js";
import {
  createScratchRoot,
  getRepositoryRoot,
  resolveRepositoryRoot,
  assertSafeRepoRelativePath,
} from "../support/repoRoot.js";
import { runNodeSync } from "../support/childProcess.js";

const root = getRepositoryRoot();
let outputNumber = 0;

function relative(file: string): string {
  return path.relative(root, file).split(path.sep).join("/");
}

function writeJson(file: string, value: unknown): void {
  writeFileSync(file, `${JSON.stringify(value, null, 2)}\n`, "utf8");
}

function fixture() {
  const scratch = createScratchRoot("s02a1-capture");
  const source = path.join(scratch, "source.ts");
  writeFileSync(
    source,
    "export const before = true;\nassert.ok(true);\n",
    "utf8",
  );
  const sourcePath = relative(source);
  const removed: ContractManifestContract = {
    id: "removed-contract",
    source: { file: sourcePath, test: "captures a contract" },
    steps: [
      {
        id: "removed-step",
        category: "asserted",
        source: { file: sourcePath, line: 2, evidence: "assert.ok(true);" },
        fixtureId: "fixture",
        parameters: [{ name: "flag", role: "semantic", value: true }],
        facets: ["capture"],
        dependsOn: [],
        obligations: ["obligation"],
      },
    ],
  };
  const survivor: ContractManifestContract = {
    ...removed,
    id: "survivor-contract",
  };
  const manifest = path.join(scratch, "manifest.json");
  const removedBaseline = path.join(scratch, "removed-baseline.json");
  const survivorBaseline = path.join(scratch, "survivor-baseline.json");
  const runnerReport = path.join(scratch, "runner-report.json");
  const ledger = path.join(scratch, "ledger.json");
  const perf = path.join(scratch, "perf.json");
  const output = `test/contracts/dsl/reductions/s02a1-${process.pid}-${outputNumber += 1}.capture.json`;
  writeJson(manifest, { schemaVersion: 1, contracts: [removed, survivor] });
  writeJson(removedBaseline, {
    testCounts: { total: 1, passed: 1, failed: 0, skipped: 0 },
    spawnCounts: { parent: 0, descendant: 0 },
    gitCalls: [],
  });
  writeJson(survivorBaseline, {
    testCounts: { total: 1, passed: 1, failed: 0, skipped: 0 },
    spawnCounts: { parent: 0, descendant: 0 },
    gitCalls: [],
  });
  writeJson(runnerReport, {
    files: [
      {
        file: "test/unit/contract-reduction-capture.test.ts",
        code: 0,
        tests: 1,
        pass: 1,
        fail: 0,
        gitSpawns: 0,
        gitMs: 0,
        gitVerbs: [],
        gitCalls: [],
        descendantGitSpawns: 0,
        descendantGitCalls: [],
      },
    ],
    totals: { filesDiscovered: 1, filesRun: 1, fail: 0, pass: 1, tests: 1 },
  });
  writeJson(ledger, {
    laneSpawns: 0,
    files: {
      [sourcePath]: { spawns: 0, tests: 1 },
    },
  });
  writeJson(perf, {
    contracts: {
      laneSpawnBaseline: 0,
      ceilingRaises: [],
      laneFileCount: 1,
    },
  });
  return {
    scratch,
    source,
    sourcePath,
    manifest: relative(manifest),
    removedBaseline: relative(removedBaseline),
    survivorBaseline: relative(survivorBaseline),
    runnerReport: relative(runnerReport),
    ledger: relative(ledger),
    perf: relative(perf),
    output,
  };
}

function options(data: ReturnType<typeof fixture>, output = data.output) {
  return {
    manifest: data.manifest,
    removedBaseline: data.removedBaseline,
    survivorBaseline: data.survivorBaseline,
    runnerReport: data.runnerReport,
    output,
    lifecycleId: "capture-lifecycle",
    removedContractId: "removed-contract",
    survivorContractId: "survivor-contract",
    ledgerPath: data.ledger,
    ledgerDelta: 0,
    perfPath: data.perf,
    perfDelta: 0,
  };
}

function mappingFile(data: ReturnType<typeof fixture>): string {
  const file = path.join(data.scratch, "mapping.json");
  writeJson(file, {
    lifecycleId: "mapping-lifecycle",
    removedContractId: "removed-contract",
    survivorContractId: "survivor-contract",
    stepMappings: [{ removed: "removed-step", survivor: "removed-step" }],
    exactMappings: [{ removed: "removed-step", survivor: "removed-step" }],
    aliasMappings: [],
    ledgerPath: data.ledger,
    ledgerDelta: 0,
    perfPath: data.perf,
    perfDelta: 0,
    predecessors: ["previous-certificate"],
    supersedes: ["older-certificate"],
  });
  return relative(file);
}

function cleanup(scratch: string, output?: string): void {
  rmSync(scratch, { recursive: true, force: true });
  if (output) {
    rmSync(path.join(root, output), { force: true });
  }
}

function diagnostic(
  action: () => unknown,
  code: string,
  message: string,
): void {
  assert.throws(action, (error: unknown) => {
    assert.ok(error instanceof Error);
    assert.equal(error.message, `${code}: ${message}`);
    return true;
  });
}

describe("contract reduction capture", () => {
  it("captures existing manifest and normalized baseline artifacts directly", () => {
    const data = fixture();
    try {
      const result = captureContractReduction(options(data));
      assert.equal(result.proof.type, "exact-prefix/v1");
      assert.equal(result.proof.removedPrefix.sourceStart, 0);
      assert.equal(result.proof.removedPrefix.targetStart, 0);
      assert.equal(result.proof.removedPrefix.length, 0);
      assert.deepEqual(result.proof.removedPrefix.records, []);
      assert.equal(result.contract.id, "removed-contract");
      assert.equal(result.baselines.removed.testCounts.passed, 1);
      assert.equal(result.runner.parent, 0);
      assert.equal(result.runner.tests, 1);
      assert.deepEqual(result.proof.ledger.tests, {
        expected: 1,
        delta: -1,
        post: 0,
      });
      assert.deepEqual(result.proof.ledger.files, {
        expected: 1,
        delta: -1,
        post: 0,
      });
      assert.equal(result.inputs.manifest.bytes, Buffer.byteLength(
        readFileSync(path.join(root, data.manifest)),
      ));
    } finally {
      cleanup(data.scratch, data.output);
    }
  });

  it("runs the CLI through the existing node seam", () => {
    const data = fixture();
    try {
      const result = runNodeSync(
        [
          "--import",
          "tsx",
          "scripts/capture-contract-reduction.ts",
          "--manifest",
          data.manifest,
          "--removed-baseline",
          data.removedBaseline,
          "--survivor-baseline",
          data.survivorBaseline,
          "--runner-report",
          data.runnerReport,
          "--output",
          data.output,
          "--ledger-path",
          data.ledger,
          "--perf-path",
          data.perf,
          "--lifecycle-id",
          "cli-lifecycle",
          "--removed-contract-id",
          "removed-contract",
          "--survivor-contract-id",
          "survivor-contract",
        ],
        root,
      );
      assert.equal(result.status, 0, result.stderr);
      const saved = JSON.parse(
        readFileSync(path.join(root, data.output), "utf8"),
      ) as { proof: { lifecycleId: string } };
      assert.equal(saved.proof.lifecycleId, "cli-lifecycle");
    } finally {
      cleanup(data.scratch, data.output);
    }
  });

  it("accepts many-to-one reviewed aliases against the survivor id", () => {
    const data = fixture();
    try {
      const result = captureContractReduction({
        ...options(data),
        aliasMappings: [
          {
            removed: "semantic-old-a",
            survivor: "survivor-contract",
            field: "parameters",
            rationale: "Both values describe the retained contract.",
            reviewed: ALIAS_REVIEW,
          },
          {
            removed: "semantic-old-b",
            survivor: "survivor-contract",
            field: "parameters",
            rationale: "Both values describe the retained contract.",
            reviewed: ALIAS_REVIEW,
          },
        ],
      });
      assert.equal(result.proof.aliasMappings.length, 2);
      assert.equal(result.proof.aliasMappings[0].survivor, "survivor-contract");
    } finally {
      cleanup(data.scratch, data.output);
    }
  });

  it("validates every mapping-file field and round-trips API and CLI output", () => {
    const data = fixture();
    const file = mappingFile(data);
    const parsed = JSON.parse(readFileSync(path.join(root, file), "utf8")) as Record<string, unknown>;
    try {
      assert.deepEqual(Object.keys(parsed).sort(), [...MAPPING_FILE_KEYS].sort());
      assert.deepEqual(validateMappingFile(parsed), parsed);
      const api = captureContractReduction({
        ...options(data),
        lifecycleId: "mapping-lifecycle",
        stepMappings: [{ removed: "removed-step", survivor: "removed-step" }],
        exactMappings: [{ removed: "removed-step", survivor: "removed-step" }],
        predecessors: ["previous-certificate"],
        supersedes: ["older-certificate"],
        ledgerDelta: 0,
        perfDelta: 0,
      });
      const cli = runNodeSync(
        [
          "--import",
          "tsx",
          "scripts/capture-contract-reduction.ts",
          "--manifest",
          data.manifest,
          "--removed-baseline",
          data.removedBaseline,
          "--survivor-baseline",
          data.survivorBaseline,
          "--runner-report",
          data.runnerReport,
          "--output",
          data.output,
          "--mapping-file",
          file,
          "--force",
        ],
        root,
      );
      assert.equal(cli.status, 0, cli.stderr);
      const saved = JSON.parse(readFileSync(path.join(root, data.output), "utf8")) as Record<string, unknown>;
      const withoutTime = (value: Record<string, unknown>) => {
        const copy = { ...value };
        delete copy.generatedAt;
        return copy;
      };
      assert.deepEqual(withoutTime(saved), withoutTime(api as unknown as Record<string, unknown>));
      assert.equal(api.proof.ledger.post, api.proof.ledger.expected);
      assert.equal(api.proof.perf.post, api.proof.perf.expected);
      assert.deepEqual(api.proof.afterIds, ["survivor-contract"]);
    } finally {
      cleanup(data.scratch, data.output);
    }
  });

  it("rejects unknown or missing mapping-file fields and conflicting CLI ids", () => {
    const data = fixture();
    const file = mappingFile(data);
    try {
      const parsed = JSON.parse(readFileSync(path.join(root, file), "utf8")) as Record<string, unknown>;
      assert.throws(() => validateMappingFile({ ...parsed, unknown: true }));
      const missing = { ...parsed };
      delete missing.lifecycleId;
      assert.throws(() => validateMappingFile(missing));
      const result = runNodeSync(
        [
          "--import",
          "tsx",
          "scripts/capture-contract-reduction.ts",
          "--manifest",
          data.manifest,
          "--removed-baseline",
          data.removedBaseline,
          "--survivor-baseline",
          data.survivorBaseline,
          "--runner-report",
          data.runnerReport,
          "--output",
          data.output,
          "--mapping-file",
          file,
          "--lifecycle-id",
          "different-lifecycle",
        ],
        root,
      );
      assert.notEqual(result.status, 0);
      assert.match(result.stderr, /CAPTURE_MAPPING_CONFLICT/);
    } finally {
      cleanup(data.scratch, data.output);
    }
  });

  it("rejects stale anchors and authored hash arguments", () => {
    const data = fixture();
    try {
      const manifestPath = path.join(root, data.manifest);
      const manifest = JSON.parse(
        readFileSync(manifestPath, "utf8"),
      ) as {
        contracts: Array<{
          steps: Array<{ source: { line: number } }>;
        }>;
      };
      manifest.contracts[0].steps[0].source.line = 99;
      writeJson(manifestPath, manifest);
      diagnostic(
        () => captureContractReduction(options(data)),
        "CAPTURE_ANCHOR",
        `${data.sourcePath}:99 is outside the source file`,
      );
      const result = runNodeSync(
        ["--import", "tsx", "scripts/capture-contract-reduction.ts", "--manifest-sha256", "abc"],
        root,
      );
      assert.notEqual(result.status, 0);
      assert.equal(
        result.stderr.trim(),
        "CAPTURE_INPUT_UNKNOWN_ARGUMENT: unknown argument --manifest-sha256; authored hashes, counts, and snapshots are not accepted",
      );
    } finally {
      cleanup(data.scratch, data.output);
    }
  });

  it("accepts asserted nonzero Git statuses from passing baselines", () => {
    const data = fixture();
    try {
      for (const baselinePath of [
        data.removedBaseline,
        data.survivorBaseline,
      ]) {
        writeJson(path.join(root, baselinePath), {
          testCounts: { total: 1, passed: 1, failed: 0, skipped: 0 },
          spawnCounts: { parent: 1, descendant: 0 },
          gitCalls: [
            {
              order: 0,
              argv: ["diff", "--no-index", "left", "right"],
              stateId: "state",
              outputId: "output",
              key: "key",
              status: 1,
              stdoutBytes: 0,
              stderrBytes: 0,
              origin: "backend",
              builder: null,
            },
          ],
        });
      }
      writeJson(path.join(root, data.ledger), {
        laneSpawns: 1,
        files: {
          [data.sourcePath]: { spawns: 1, tests: 1 },
        },
      });
      writeJson(path.join(root, data.perf), {
        contracts: {
          laneSpawnBaseline: 1,
          ceilingRaises: [],
          laneFileCount: 1,
        },
      });
      const result = captureContractReduction({
        ...options(data),
        ledgerDelta: -1,
        perfDelta: -1,
      });
      assert.equal(result.baselines.removed.gitCalls[0].status, 1);
    } finally {
      cleanup(data.scratch, data.output);
    }
  });

  it("rejects step mappings to survivor steps that do not exist", () => {
    const data = fixture();
    try {
      diagnostic(
        () =>
          captureContractReduction({
            ...options(data),
            stepMappings: [
              { removed: "removed-step", survivor: "missing-step" },
            ],
          }),
        "CAPTURE_INPUT",
        "step mapping refers to missing survivor step missing-step",
      );
    } finally {
      cleanup(data.scratch, data.output);
    }
  });

  it("captures unmapped steps from a richer survivor", () => {
    const data = fixture();
    try {
      const manifestPath = path.join(root, data.manifest);
      const manifest = JSON.parse(
        readFileSync(manifestPath, "utf8"),
      ) as {
        contracts: ContractManifestContract[];
      };
      const survivor = manifest.contracts.find(
        (contract) => contract.id === "survivor-contract",
      );
      assert.ok(survivor);
      survivor.steps.push({
        ...survivor.steps[0],
        id: "survivor-extra-step",
      });
      writeJson(manifestPath, manifest);

      const result = captureContractReduction(options(data));
      assert.deepEqual(result.proof.survivorExtras, [
        "survivor-extra-step",
      ]);
    } finally {
      cleanup(data.scratch, data.output);
    }
  });

  it("rejects missing runner fields, failed tests, and unrecorded calls", () => {
    const data = fixture();
    try {
      const reportPath = path.join(root, data.runnerReport);
      const report = JSON.parse(readFileSync(reportPath, "utf8")) as Record<string, unknown>;
      const file = (report.files as Array<Record<string, unknown>>)[0];
      delete file.gitSpawns;
      writeJson(reportPath, report);
      diagnostic(
        () => captureContractReduction(options(data)),
        "CAPTURE_RUNNER_MISSING_FIELD",
        "runner.files[0].gitSpawns is required",
      );
      file.gitSpawns = 1;
      file.gitCalls = [];
      writeJson(reportPath, report);
      diagnostic(
        () => captureContractReduction(options(data)),
        "CAPTURE_RUNNER_UNRECORDED",
        "runner report contains unrecorded git spawns",
      );
      file.gitSpawns = 1;
      file.gitCalls = [{ order: 0 }];
      file.fail = 1;
      writeJson(reportPath, report);
      diagnostic(
        () => captureContractReduction(options(data)),
        "CAPTURE_RUNNER_FAILED",
        "runner file test/unit/contract-reduction-capture.test.ts did not pass",
      );
    } finally {
      cleanup(data.scratch, data.output);
    }
  });

  it("preserves exact byte hashes and semantic determinism without overwrite", () => {
    const data = fixture();
    try {
      const first = captureContractReduction(options(data));
      diagnostic(
        () => captureContractReduction(options(data)),
        "CAPTURE_OUTPUT_EXISTS",
        `capture output already exists: ${data.output}; pass --force to overwrite`,
      );
      const second = captureContractReduction({ ...options(data), force: true });
      const left = { ...first, generatedAt: "<generated>" };
      const right = { ...second, generatedAt: "<generated>" };
      assert.deepEqual(left, right);
      const bytes = readFileSync(path.join(root, data.survivorBaseline));
      assert.equal(
        first.inputs.survivorBaseline.sha256,
        createHash("sha256").update(bytes).digest("hex"),
      );
      assert.equal(first.inputs.survivorBaseline.raw, bytes.toString("utf8"));
    } finally {
      cleanup(data.scratch, data.output);
    }
  });

  it("rejects unknown fields, invalid prefixes, duplicate survivors, and unsafe output", () => {
    const data = fixture();
    try {
      const certificate = captureContractReduction(options(data));
      diagnostic(
        () => validateContractReduction({ ...certificate, unknown: true }),
        "REDUCTION_INPUT_UNKNOWN_FIELD",
        "reduction capture has unknown field unknown",
      );
      diagnostic(
        () => validateExactPrefixProof({
          type: "exact-prefix/v1",
          lifecycleId: certificate.proof.lifecycleId,
          capture: certificate.proof.capture,
          removedContractId: "a",
          survivorContractId: "b",
          removedPrefix: {
            sourceStart: 1,
            targetStart: 0,
            length: 1,
            records: [],
          },
          stepMappings: [{ removed: "a", survivor: "b" }],
          exactMappings: [],
          aliasMappings: [],
          survivorExtras: [],
          afterIds: ["b"],
          ledger: {
            path: "test/contracts/ledger.json",
            expected: 0,
            delta: 0,
            post: 0,
            tests: {
              expected: 1,
              delta: -1,
              post: 0,
            },
            files: {
              expected: 1,
              delta: -1,
              post: 0,
            },
          },
          perf: {
            path: "test/perf-budgets.json",
            expected: 0,
            delta: 0,
            post: 0,
          },
          predecessors: [],
          supersedes: [],
        }),
        "REDUCTION_INPUT",
        "exact-prefix/v1 proof must have sourceStart and targetStart at zero",
      );
      const badSurvivors = {
        ...certificate.proof,
        afterIds: ["survivor-contract", "survivor-contract"],
      };
      diagnostic(
        () => validateContractReduction({ ...certificate, proof: badSurvivors }),
        "REDUCTION_INPUT",
        "proof.afterIds must not contain duplicate ids",
      );
      diagnostic(
        () =>
          validateContractReduction({
            ...certificate,
            proof: {
              ...certificate.proof,
              ledger: {
                ...certificate.proof.ledger,
                expected: 1,
                delta: -1,
                post: 0,
              },
            },
          }),
        "REDUCTION_INPUT",
        "proof.ledger.delta must equal the negative removed prefix length",
      );
      diagnostic(
        () => captureContractReduction(options(data, data.sourcePath)),
        "CAPTURE_PATH",
        "output path must be under test/contracts/dsl/reductions and end .capture.json",
      );
      diagnostic(
        () => assertSafeRepoRelativePath("../escape"),
        "CAPTURE_PATH",
        "repository path contains an unsafe segment: ../escape",
      );
    } finally {
      cleanup(data.scratch, data.output);
    }
  });

  it("rejects output symlink escapes and resolves compiled roots to the checkout", () => {
    const data = fixture();
    const link = path.join(root, "test", "contracts", "dsl", "reductions", `escape-${process.pid}`);
    try {
      mkdirSync(path.dirname(link), { recursive: true });
      symlinkSync(path.dirname(root), link, "junction");
      diagnostic(
        () => captureContractReduction(options(
          data,
          `test/contracts/dsl/reductions/${path.basename(link)}/escaped.capture.json`,
        )),
        "CAPTURE_PATH",
        `output path escapes the repository through a symbolic link: test/contracts/dsl/reductions/${path.basename(link)}/escaped.capture.json`,
      );
      const compiledProbe = path.join(root, "test-results", "compiled", `root-probe-${process.pid}`);
      mkdirSync(path.join(compiledProbe, "src"), { recursive: true });
      mkdirSync(path.join(compiledProbe, "test"), { recursive: true });
      writeJson(path.join(compiledProbe, "package.json"), { name: "probe" });
      const anchor = path.join(compiledProbe, "test", "anchor.js");
      writeFileSync(anchor, "", "utf8");
      assert.equal(path.normalize(resolveRepositoryRoot(anchor)), path.normalize(root));
      rmSync(compiledProbe, { recursive: true, force: true });
    } finally {
      rmSync(link, { recursive: true, force: true });
      cleanup(data.scratch, data.output);
    }
  });

  it("keeps the repo-root scratch contract under real test-results", () => {
    const scratch = createScratchRoot("portability");
    try {
      assert.ok(path.normalize(scratch).startsWith(path.normalize(path.join(root, "test-results"))));
    } finally {
      rmSync(scratch, { recursive: true, force: true });
    }
  });
});
