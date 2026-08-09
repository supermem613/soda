import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import {
  existsSync,
  mkdirSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { join, resolve } from "node:path";
import { describe, it } from "node:test";
import {
  hashContractReduction,
  validateContractReduction,
  type ContractReductionCapture,
} from "../contracts/dsl/reduction.js";
import { createScratchRoot, getRepositoryRoot } from "../support/repoRoot.js";

const repositoryRoot = getRepositoryRoot();
const exactCapturePath =
  "test/contracts/dsl/reductions/interlock-raw-commit-into-uninit.capture.json";
const exactCaptureSemanticHash =
  "d12e443c80eda098eda1376a414cbaeb55bd0304cfbb0bb1ecdd938eaf8b6065";
const exactCaptureByteHash =
  "c175035aedd69f0a58ae6055f35196a8e677028ee2303d2ae57202ce2a092d6a";
const interlockRemovedFile = "test/contracts/git/interlock-raw-commit-contract.test.ts";
const palRelocationRemovedFile = "test/contracts/diff/batched-attribution.test.ts";
const fixtureLedgerRaws = new Map<string, string>();

type LaneTransitionModule = typeof import("../contracts/dsl/laneTransition.js");
type VerifierModule = typeof import("../../scripts/verify-contract-obligations.js");
type CaptureModule = typeof import("../../scripts/capture-contract-lane-transition.js");

async function laneTransitionModule(): Promise<LaneTransitionModule> {
  try {
    return await import("../contracts/dsl/laneTransition.js");
  } catch (error) {
    assert.fail(
      `lane transition framework is missing: ${
        error instanceof Error ? error.message : String(error)
      }`,
    );
  }
}

async function verifierModule(): Promise<VerifierModule> {
  try {
    return await import("../../scripts/verify-contract-obligations.js");
  } catch (error) {
    assert.fail(
      `lane transition verifier is missing: ${
        error instanceof Error ? error.message : String(error)
      }`,
    );
  }
}

async function captureModule(): Promise<CaptureModule> {
  try {
    return await import("../../scripts/capture-contract-lane-transition.js");
  } catch (error) {
    assert.fail(
      `lane transition capture is missing: ${
        error instanceof Error ? error.message : String(error)
      }`,
    );
  }
}

function json(value: unknown): string {
  return `${JSON.stringify(value, null, 2)}\n`;
}

function sha256Bytes(bytes: Buffer | string): string {
  return createHash("sha256").update(bytes).digest("hex");
}

function assertThrowsCode(action: () => unknown, code: string): void {
  try {
    action();
  } catch (error) {
    assert.equal((error as { code?: string }).code, code);
    return;
  }
  assert.fail(`Expected ${code}`);
}

function captureInput(path: string, raw: string) {
  const bytes = Buffer.byteLength(raw);
  return { path, sha256: sha256Bytes(raw), bytes, raw };
}

function runnerEvidence(path: string, raw: string) {
  const input = captureInput(path, raw);
  const parsed = JSON.parse(raw) as {
    files: Array<{
      file: string;
      gitSpawns: number;
      descendantGitSpawns?: number;
      tests: number;
      gitCalls?: unknown[];
      unrecordedGitSpawns?: number;
    }>;
  };
  const files = parsed.files.map((file) => ({
    file: file.file,
    gitSpawns: file.gitSpawns,
    descendantGitSpawns: file.descendantGitSpawns ?? 0,
    tests: file.tests,
    gitCallCount: file.gitCalls?.length ?? 0,
  })).sort((left, right) => left.file < right.file ? -1 : left.file > right.file ? 1 : 0);
  return {
    original: { path: input.path, sha256: input.sha256, bytes: input.bytes },
    totals: {
      parent: files.reduce((sum, file) => sum + file.gitSpawns, 0),
      descendantSpawns: files.reduce((sum, file) => sum + file.descendantGitSpawns, 0),
      tests: files.reduce((sum, file) => sum + file.tests, 0),
      files: files.length,
      unrecorded: parsed.files.reduce((sum, file) => sum + (file.unrecordedGitSpawns ?? 0), 0),
    },
    files,
  };
}

function runnerReport(fileSpawns: Record<string, {
  spawns: number;
  tests: number;
  descendantSpawns?: number;
  gitCallCount?: number;
}>): string {
  const files = Object.entries(fileSpawns).map(([file, entry]) => ({
    file,
    code: 0,
    tests: entry.tests,
    pass: entry.tests,
    fail: 0,
    gitSpawns: entry.spawns,
    gitMs: 0,
    gitVerbs: [],
    gitCalls: Array.from({ length: entry.gitCallCount ?? entry.spawns }, (_, index) => ({
      argv: ["status"],
      order: index,
    })),
    descendantGitSpawns: entry.descendantSpawns ?? 0,
    descendantGitCalls: [],
  }));
  const tests = files.reduce((sum, file) => sum + file.tests, 0);
  return json({
    files,
    totals: {
      filesDiscovered: files.length,
      filesRun: files.length,
      fail: 0,
      pass: tests,
      tests,
    },
  });
}

function ledgerRaw(fileRows: Record<string, { spawns: number; tests: number }>): string {
  const files = Object.fromEntries(
    Object.entries(fileRows).sort(([left], [right]) => left < right ? -1 : left > right ? 1 : 0),
  );
  return json({
    laneSpawns: Object.values(files).reduce((sum, entry) => sum + entry.spawns, 0),
    files,
  });
}

function removedLedgerEvidence(
  path: string,
  raw: string,
  file: string,
): {
  path: string;
  sha256: string;
  bytes: number;
  file: string;
  spawns: number;
  tests: number;
} {
  const input = captureInput(path, raw);
  fixtureLedgerRaws.set(path, raw);
  const ledger = JSON.parse(raw) as {
    files: Record<string, { spawns: number; tests: number }>;
  };
  const row = ledger.files[file];
  assert.ok(row);
  return {
    path,
    sha256: input.sha256,
    bytes: input.bytes,
    file,
    spawns: row.spawns,
    tests: row.tests,
  };
}

type CompactRunnerRow = {
  file: string;
  gitSpawns: number;
  descendantGitSpawns: number;
  tests: number;
  gitCallCount: number;
};

function compactRunnerEvidence(path: string, rows: readonly CompactRunnerRow[]) {
  const sorted = [...rows].sort((left, right) => left.file < right.file ? -1 : left.file > right.file ? 1 : 0);
  const raw = json({ files: sorted });
  return {
    original: {
      path,
      sha256: sha256Bytes(raw),
      bytes: Buffer.byteLength(raw),
    },
    totals: {
      parent: sorted.reduce((sum, row) => sum + row.gitSpawns, 0),
      descendantSpawns: sorted.reduce((sum, row) => sum + row.descendantGitSpawns, 0),
      tests: sorted.reduce((sum, row) => sum + row.tests, 0),
      files: sorted.length,
      unrecorded: 0,
    },
    files: sorted,
  };
}

function runnerRowsFromExactCapture(): CompactRunnerRow[] {
  const capture = JSON.parse(
    readFileSync(resolve(repositoryRoot, exactCapturePath), "utf8"),
  ) as ContractReductionCapture;
  const report = JSON.parse(capture.inputs.runnerReport.raw) as {
    files: Array<{
      file: string;
      gitSpawns: number;
      descendantGitSpawns?: number;
      tests: number;
      gitCalls?: unknown[];
    }>;
  };
  return report.files.map((file) => ({
    file: file.file,
    gitSpawns: file.gitSpawns,
    descendantGitSpawns: file.descendantGitSpawns ?? 0,
    tests: file.tests,
    gitCallCount: file.gitCalls?.length ?? 0,
  })).sort((left, right) => left.file < right.file ? -1 : left.file > right.file ? 1 : 0);
}

function ledgerRowsFromCanonicalPre(): Record<string, { spawns: number; tests: number }> {
  return (JSON.parse(readFileSync(
    resolve(repositoryRoot, "test/contracts/dsl/lane-transitions/interlock-pre-ledger.json"),
    "utf8",
  )) as { files: Record<string, { spawns: number; tests: number }> }).files;
}

function syntheticReductionCapture(
  lifecycleId: string,
  removedContractId: string,
  removedFile: string,
  capturePath: string,
  delta: { spawns: number; measuredSpawns?: number; tests: number; files: number },
): ContractReductionCapture {
  const certificate = structuredClone(
    JSON.parse(readFileSync(resolve(repositoryRoot, exactCapturePath), "utf8")),
  ) as ContractReductionCapture;
  const originalRemovedContractId = certificate.contract.id;
  certificate.generatedAt = "2026-08-07T00:00:00.000Z";
  certificate.proof.lifecycleId = lifecycleId;
  certificate.proof.removedContractId = removedContractId;
  certificate.proof.capture.path = capturePath;
  certificate.proof.capture.sha256 = "0".repeat(64);
  certificate.proof.ledger.delta = delta.spawns;
  certificate.proof.perf.delta = delta.measuredSpawns ?? delta.spawns;
  certificate.proof.ledger.tests.delta = delta.tests;
  certificate.proof.ledger.files.delta = delta.files;
  certificate.proof.removedPrefix.length = Math.abs(delta.spawns);
  const targetRecords = Math.abs(delta.spawns);
  certificate.proof.removedPrefix.records = certificate.proof.removedPrefix.records.slice(0, targetRecords);
  while (certificate.proof.removedPrefix.records.length < targetRecords) {
    const last = structuredClone(certificate.proof.removedPrefix.records.at(-1));
    assert.ok(last);
    last.order = certificate.proof.removedPrefix.records.length;
    certificate.proof.removedPrefix.records.push(last);
  }
  certificate.baselines.removed.gitCalls = structuredClone(certificate.proof.removedPrefix.records);
  certificate.proof.ledger.post = certificate.proof.ledger.expected + delta.spawns;
  certificate.proof.perf.post = certificate.proof.perf.expected + (delta.measuredSpawns ?? delta.spawns);
  certificate.proof.ledger.tests.post = certificate.proof.ledger.tests.expected + delta.tests;
  certificate.proof.ledger.files.post = certificate.proof.ledger.files.expected + delta.files;
  certificate.contract.id = removedContractId;
  certificate.contract.source.file = removedFile;
  const manifest = JSON.parse(certificate.inputs.manifest.raw) as {
    contracts: ContractReductionCapture["contract"][];
  };
  const removedIndex = manifest.contracts.findIndex(
    (contract) => contract.id === originalRemovedContractId,
  );
  assert.notEqual(removedIndex, -1);
  manifest.contracts[removedIndex] = structuredClone(certificate.contract);
  certificate.inputs.manifest = captureInput(certificate.inputs.manifest.path, json(manifest));
  certificate.runner.parent = 7;
  certificate.runner.descendant = 0;
  certificate.runner.tests = 2;
  certificate.runner.files = ["test/contracts/synthetic-kept.test.ts", removedFile];
  certificate.proof.capture.sha256 = hashContractReduction(certificate);
  return validateContractReduction(certificate);
}

function genesis(mod: LaneTransitionModule, totals = {
  attributedSpawns: 910,
  measuredSpawns: 903,
  descendantSpawns: 27,
  tests: 83,
  files: 49,
}) {
  return mod.validateLaneTransitionGenesis({
    schemaVersion: 1,
    generatedAt: "2026-08-07T00:00:00.000Z",
    genesis: {
      type: mod.LANE_TRANSITION_GENESIS_TYPE,
      ...totals,
      raiseSum: 19,
      evidence: [
        {
          role: "exact-prefix-capture",
          path: exactCapturePath,
          sha256: exactCaptureSemanticHash,
        },
        {
          role: "perf-budget-snapshot",
          path: "test/contracts/dsl/lane-transitions/genesis-perf-budget.json",
          sha256: sha256Bytes(readFileSync(resolve(repositoryRoot, "test/contracts/dsl/lane-transitions/genesis-perf-budget.json"))),
        },
      ],
    },
  });
}

function sidecar(
  mod: LaneTransitionModule,
  lifecycleId: string,
  removedContractId: string,
  removedFile: string,
  delta: {
    attributedSpawns: number;
    measuredSpawns: number;
    descendantSpawns: number;
    tests: number;
    files: number;
  },
  evidence = {
    role: "exact-prefix-capture",
    path: exactCapturePath,
    sha256: exactCaptureSemanticHash,
  },
  capturePath = `test/contracts/dsl/lane-transitions/${lifecycleId}.transition.json`,
) {
  const preRaw = runnerReport({
    [removedFile]: {
      spawns: Math.abs(delta.measuredSpawns),
      tests: Math.abs(delta.tests),
    },
    "kept.test.ts": { spawns: 1, tests: 1 },
  });
  const postRaw = runnerReport({ "kept.test.ts": { spawns: 1, tests: 1 } });
  const preLedgerRaw = ledgerRaw({
    [removedFile]: {
      spawns: Math.abs(delta.attributedSpawns),
      tests: Math.abs(delta.tests),
    },
    "kept.test.ts": { spawns: 1, tests: 1 },
  });
  const value = {
    schemaVersion: 1,
    generatedAt: "2026-08-07T00:00:00.000Z",
    transition: {
      type: mod.LANE_TRANSITION_TYPE,
      kind: "exact-prefix",
      lifecycleId,
      capture: { path: capturePath, sha256: "0".repeat(64) },
      support: { removedContractId, removedFile },
      semanticEvidence: [evidence],
      removedLedger: removedLedgerEvidence(
        `test-results/${lifecycleId}-pre-ledger.json`,
        preLedgerRaw,
        removedFile,
      ),
      preRunner: runnerEvidence(`test-results/${lifecycleId}-pre.json`, preRaw),
      postRunner: runnerEvidence(`test-results/${lifecycleId}-post.json`, postRaw),
      delta,
    },
  };
  value.transition.capture.sha256 = mod.hashLaneTransition(value);
  return mod.validateLaneTransition(value);
}

function palSidecar(
  mod: LaneTransitionModule,
  lifecycleId: string,
  removedContractId: string,
  removedFile: string,
  delta: {
    attributedSpawns: number;
    measuredSpawns: number;
    descendantSpawns: number;
    tests: number;
    files: number;
  },
  capturePath = `test/contracts/dsl/lane-transitions/${lifecycleId}.transition.json`,
) {
  const preRaw = runnerReport({
    [removedFile]: {
      spawns: Math.abs(delta.measuredSpawns),
      tests: Math.abs(delta.tests),
    },
    "kept.test.ts": { spawns: 1, tests: 1 },
  });
  const postRaw = runnerReport({ "kept.test.ts": { spawns: 1, tests: 1 } });
  const preLedgerRaw = ledgerRaw({
    [removedFile]: {
      spawns: Math.abs(delta.attributedSpawns),
      tests: Math.abs(delta.tests),
    },
    "kept.test.ts": { spawns: 1, tests: 1 },
  });
  const semanticEvidence = [
    {
      role: "replacement-component",
      path: `test/component/${lifecycleId}-replacement.test.ts`,
    },
    {
      role: "residual-real-git-boundary",
      path: `test/contracts/diff/${lifecycleId}-residual.test.ts`,
    },
    {
      role: "relocation-oracle",
      path: `test/unit/${lifecycleId}-oracle.test.ts`,
    },
  ].map((evidence) => ({
    ...evidence,
    sha256: sha256Bytes(`${evidence.role}\n`),
  }));
  const value = {
    schemaVersion: 1,
    generatedAt: "2026-08-07T00:00:00.000Z",
    transition: {
      type: mod.LANE_TRANSITION_TYPE,
      kind: "pal-relocation",
      lifecycleId,
      capture: { path: capturePath, sha256: "0".repeat(64) },
      support: { removedContractId, removedFile },
      removedContract: {
        id: removedContractId,
        source: { file: removedFile, test: "removed" },
        steps: [
          {
            id: "removed-step",
            category: "asserted",
            source: { file: removedFile, line: 1, evidence: "removed" },
            fixtureId: "fixture",
            parameters: [],
            facets: [],
            dependsOn: [],
            obligations: [],
          },
        ],
      },
      semanticEvidence,
      removedLedger: removedLedgerEvidence(
        `test-results/${lifecycleId}-pre-ledger.json`,
        preLedgerRaw,
        removedFile,
      ),
      preRunner: runnerEvidence(`test-results/${lifecycleId}-pre.json`, preRaw),
      postRunner: runnerEvidence(`test-results/${lifecycleId}-post.json`, postRaw),
      delta,
    },
  };
  value.transition.capture.sha256 = mod.hashLaneTransition(value);
  return mod.validateLaneTransition(value);
}

function writeFixtureSet(
  root: string,
  mod: LaneTransitionModule,
  transitions: readonly ReturnType<typeof sidecar>[],
  totals = { attributedSpawns: 876, measuredSpawns: 869, descendantSpawns: 27, tests: 81, files: 47 },
): void {
  rmSync(join(root, "test", "contracts", "dsl", "lane-transitions"), {
    recursive: true,
    force: true,
  });
  mkdirSync(join(root, "test", "contracts", "dsl", "lane-transitions"), {
    recursive: true,
  });
  mkdirSync(join(root, "test", "contracts", "dsl", "reductions"), {
    recursive: true,
  });
  mkdirSync(join(root, "test", "contracts"), { recursive: true });
  mkdirSync(join(root, "test"), { recursive: true });
  writeFileSync(
    join(root, exactCapturePath),
    readFileSync(resolve(repositoryRoot, exactCapturePath)),
  );
  writeFileSync(
    join(root, "test", "contracts", "dsl", "lane-transitions", "genesis-perf-budget.json"),
    readFileSync(resolve(repositoryRoot, "test/contracts/dsl/lane-transitions/genesis-perf-budget.json")),
  );
  const seededGenesis = genesis(mod);
  writeFileSync(
    join(root, "test", "contracts", "dsl", "lane-transitions", "genesis.json"),
    json(seededGenesis),
    "utf8",
  );
  let runnerRows = runnerRowsFromExactCapture();
  let ledgerRows = ledgerRowsFromCanonicalPre();
  for (const transition of transitions) {
    const removedFile = transition.transition.support.removedFile;
    transition.transition.preRunner = compactRunnerEvidence(
      `test-results/${transition.transition.lifecycleId}-pre.json`,
      runnerRows,
    );
    const preLedgerRaw = ledgerRaw(ledgerRows);
    transition.transition.removedLedger = removedLedgerEvidence(
      `test-results/${transition.transition.lifecycleId}-pre-ledger.json`,
      preLedgerRaw,
      removedFile,
    );
    runnerRows = runnerRows.filter((row) => row.file !== removedFile);
    transition.transition.postRunner = compactRunnerEvidence(
      `test-results/${transition.transition.lifecycleId}-post.json`,
      runnerRows,
    );
    const nextLedgerRows = { ...ledgerRows };
    delete nextLedgerRows[removedFile];
    ledgerRows = nextLedgerRows;
    transition.transition.capture.sha256 = "0".repeat(64);
    transition.transition.capture.sha256 = mod.hashLaneTransition(transition);
    const ledgerPath = join(root, ...transition.transition.removedLedger.path.split("/"));
    mkdirSync(join(ledgerPath, ".."), { recursive: true });
    writeFileSync(ledgerPath, preLedgerRaw, "utf8");
    writeFileSync(join(root, transition.transition.capture.path), json(transition), "utf8");
    for (const evidence of transition.transition.semanticEvidence) {
      mkdirSync(join(root, evidence.path, ".."), { recursive: true });
      writeFileSync(join(root, evidence.path), `${evidence.role}\n`, "utf8");
    }
  }
  const capture = JSON.parse(
    readFileSync(resolve(repositoryRoot, exactCapturePath), "utf8"),
  ) as { runner: { files: string[] } };
  const removedFiles = new Set(transitions.map((transition) => transition.transition.support.removedFile));
  const liveFileNames = capture.runner.files.filter((file) => !removedFiles.has(file));
  const liveFiles: Record<string, { spawns: number; tests: number }> = {};
  const terminalLedgerSpawns = Object.values(ledgerRows).reduce((sum, row) => sum + row.spawns, 0);
  const terminalLedgerTests = Object.values(ledgerRows).reduce((sum, row) => sum + row.tests, 0);
  if (
    terminalLedgerSpawns === totals.attributedSpawns
    && terminalLedgerTests === totals.tests
    && Object.keys(ledgerRows).length === totals.files
  ) {
    Object.assign(liveFiles, ledgerRows);
  } else {
    while (liveFileNames.length < totals.files) {
      liveFileNames.push(`test/contracts/added-${liveFileNames.length}.test.ts`);
    }
    for (const [index, file] of liveFileNames.slice(0, totals.files).entries()) {
      liveFiles[file] = {
        spawns: index === 0 ? totals.attributedSpawns : 0,
        tests: index === 0 ? totals.tests : 0,
      };
    }
  }
  writeFileSync(
    join(root, "test", "contracts", "ledger.json"),
    json({ laneSpawns: totals.attributedSpawns, files: liveFiles }),
    "utf8",
  );
  writeFileSync(
    join(root, "test", "perf-budgets.json"),
    json({
      contracts: {
        laneSpawnBaseline: totals.measuredSpawns - 19,
        ceilingRaises: [{ spawns: 19, date: "2026-08-07", reason: "fixture", approver: "Marcus Markiewicz" }],
        laneFileCount: totals.files,
        laneDescendantSpawns: totals.descendantSpawns,
      },
    }),
    "utf8",
  );
}

describe("contract lane transition sidecars", () => {
  it("keeps the immutable exact-prefix certificate byte-identical and valid", async () => {
    const verifier = await verifierModule();
    const bytes = readFileSync(resolve(repositoryRoot, exactCapturePath));
    assert.equal(sha256Bytes(bytes), exactCaptureByteHash);
    assert.doesNotThrow(() =>
      verifier.verifyContractReduction(exactCapturePath, repositoryRoot),
    );
    assert.equal(sha256Bytes(readFileSync(resolve(repositoryRoot, exactCapturePath))), exactCaptureByteHash);
  });

  it("verifies the real canonical lane transition fold", async () => {
    const verifier = await verifierModule();
    assert.doesNotThrow(() => verifier.verifyLaneTransitionSet(repositoryRoot));
  });

  it("folds two disjoint transitions in either order", async () => {
    const mod = await laneTransitionModule();
    const root = genesis(mod);
    const interlock = sidecar(
      mod,
      "interlock-raw-commit-into-uninit",
      "interlock-raw-commit",
      interlockRemovedFile,
      { attributedSpawns: -10, measuredSpawns: -10, descendantSpawns: 0, tests: -1, files: -1 },
    );
    const pal = sidecar(
      mod,
      "pal-consumer-exit",
      "pal-consumer",
      palRelocationRemovedFile,
      { attributedSpawns: -24, measuredSpawns: -24, descendantSpawns: 0, tests: -1, files: -1 },
    );
    assert.deepEqual(mod.foldLaneTransitions(root, [interlock, pal]), {
      attributedSpawns: 876,
      measuredSpawns: 869,
      descendantSpawns: 27,
      tests: 81,
      files: 47,
    });
    assert.deepEqual(
      mod.foldLaneTransitions(root, [pal, interlock]),
      mod.foldLaneTransitions(root, [interlock, pal]),
    );
  });

  it("rejects duplicate lifecycle ids, overlapping support, positive deltas, and tampering", async () => {
    const mod = await laneTransitionModule();
    const root = genesis(mod);
    const first = sidecar(
      mod,
      "interlock-raw-commit-into-uninit",
      "interlock-raw-commit",
      interlockRemovedFile,
      { attributedSpawns: -10, measuredSpawns: -10, descendantSpawns: 0, tests: -1, files: -1 },
    );
    const duplicateId = sidecar(
      mod,
      "interlock-raw-commit-into-uninit",
      "pal-consumer",
      palRelocationRemovedFile,
      { attributedSpawns: -24, measuredSpawns: -24, descendantSpawns: 0, tests: -1, files: -1 },
    );
    assert.throws(() => mod.foldLaneTransitions(root, [first, duplicateId]), /duplicate lifecycle id/u);
    const duplicateContract = sidecar(
      mod,
      "other-lifecycle",
      "interlock-raw-commit",
      palRelocationRemovedFile,
      { attributedSpawns: -24, measuredSpawns: -24, descendantSpawns: 0, tests: -1, files: -1 },
    );
    assert.throws(() => mod.foldLaneTransitions(root, [first, duplicateContract]), /removed contract/u);
    const duplicateFile = sidecar(
      mod,
      "file-overlap",
      "pal-consumer",
      interlockRemovedFile,
      { attributedSpawns: -24, measuredSpawns: -24, descendantSpawns: 0, tests: -1, files: -1 },
    );
    assert.throws(() => mod.foldLaneTransitions(root, [first, duplicateFile]), /removed file/u);
    assert.throws(
      () => sidecar(
        mod,
        "bad-positive",
        "bad-contract",
        "test/contracts/bad.test.ts",
        { attributedSpawns: 1, measuredSpawns: 0, descendantSpawns: 0, tests: -1, files: -1 },
      ),
      /attributedSpawns/u,
    );
    assert.throws(
      () => sidecar(
        mod,
        "bad-zero-attributed",
        "bad-attributed-contract",
        "test/contracts/bad-attributed.test.ts",
        { attributedSpawns: 0, measuredSpawns: 0, descendantSpawns: 0, tests: -1, files: -1 },
      ),
      /attributedSpawns/u,
    );
    assert.throws(
      () => sidecar(
        mod,
        "bad-zero-tests",
        "bad-tests-contract",
        "test/contracts/bad-tests.test.ts",
        { attributedSpawns: -1, measuredSpawns: 0, descendantSpawns: 0, tests: 0, files: -1 },
      ),
      /tests/u,
    );
    assert.throws(
      () => sidecar(
        mod,
        "bad-zero-files",
        "bad-files-contract",
        "test/contracts/bad-files.test.ts",
        { attributedSpawns: -1, measuredSpawns: 0, descendantSpawns: 0, tests: -1, files: 0 },
      ),
      /files/u,
    );
    assert.throws(
      () => sidecar(
        mod,
        "bad-multi-files",
        "bad-multi-files-contract",
        "test/contracts/bad-multi-files.test.ts",
        { attributedSpawns: -1, measuredSpawns: 0, descendantSpawns: 0, tests: -1, files: -2 },
      ),
      /files/u,
    );
    const tampered = structuredClone(first);
    tampered.transition.delta.measuredSpawns = -11;
    assert.throws(() => mod.assertLaneTransitionHash(tampered), /sha256/u);
  });

  it("verifies semantic evidence, global folds, and omitted transitions", async () => {
    const mod = await laneTransitionModule();
    const verifier = await verifierModule();
    const first = palSidecar(
      mod,
      "interlock-raw-commit-into-uninit",
      "interlock-raw-commit",
      interlockRemovedFile,
      { attributedSpawns: -10, measuredSpawns: -10, descendantSpawns: 0, tests: -1, files: -1 },
    );
    const second = palSidecar(
      mod,
      "pal-consumer-exit",
      "pal-consumer",
      palRelocationRemovedFile,
      { attributedSpawns: -24, measuredSpawns: -24, descendantSpawns: 0, tests: -1, files: -1 },
    );
    const root = createScratchRoot("lane-transition-verifier");
    try {
      writeFixtureSet(root, mod, [first, second]);
      assert.doesNotThrow(() => verifier.verifyLaneTransitionSet(root));
      const reverseFirst = palSidecar(
        mod,
        "reverse-first-exit",
        "interlock-raw-commit",
        interlockRemovedFile,
        { attributedSpawns: -10, measuredSpawns: -10, descendantSpawns: 0, tests: -1, files: -1 },
        "test/contracts/dsl/lane-transitions/z-reverse-first.transition.json",
      );
      const reverseSecond = palSidecar(
        mod,
        "reverse-second-exit",
        "pal-consumer",
        palRelocationRemovedFile,
        { attributedSpawns: -24, measuredSpawns: -24, descendantSpawns: 0, tests: -1, files: -1 },
        "test/contracts/dsl/lane-transitions/a-reverse-second.transition.json",
      );
      writeFixtureSet(root, mod, [reverseFirst, reverseSecond]);
      assert.doesNotThrow(() => verifier.verifyLaneTransitionSidecar(
        reverseFirst.transition.capture.path,
        root,
      ));
      assert.doesNotThrow(() => verifier.verifyLaneTransitionSidecar(
        reverseSecond.transition.capture.path,
        root,
      ));
      assert.doesNotThrow(() => verifier.verifyLaneTransitionSet(root));
      writeFixtureSet(root, mod, [first, second]);

      const ambiguous = JSON.parse(readFileSync(
        join(root, second.transition.capture.path),
        "utf8",
      )) as typeof second;
      const firstOnDisk = JSON.parse(readFileSync(
        join(root, first.transition.capture.path),
        "utf8",
      )) as typeof first;
      ambiguous.transition.preRunner = structuredClone(firstOnDisk.transition.preRunner);
      ambiguous.transition.postRunner = compactRunnerEvidence(
        "test-results/ambiguous-post.json",
        firstOnDisk.transition.preRunner.files.filter(
          (file) => file.file !== ambiguous.transition.support.removedFile,
        ),
      );
      ambiguous.transition.capture.sha256 = mod.hashLaneTransition(ambiguous);
      writeFileSync(join(root, ambiguous.transition.capture.path), json(ambiguous), "utf8");
      assertThrowsCode(
        () => verifier.verifyLaneTransitionSet(root),
        "LANE_TRANSITION_VERIFY_CHAIN",
      );
      writeFixtureSet(root, mod, [first, second]);

      for (const field of [
        "attributedSpawns",
        "measuredSpawns",
        "descendantSpawns",
        "tests",
        "files",
      ] as const) {
        const genesisPath = join(root, "test", "contracts", "dsl", "lane-transitions", "genesis.json");
        const mutated = JSON.parse(readFileSync(genesisPath, "utf8")) as ReturnType<typeof genesis>;
        mutated.genesis[field] += 1;
        writeFileSync(genesisPath, json(mutated), "utf8");
        assert.throws(() => verifier.verifyLaneTransitionSet(root), /genesis/u);
        writeFixtureSet(root, mod, [first, second]);
      }

      const genesisPath = join(root, "test", "contracts", "dsl", "lane-transitions", "genesis.json");
      const wrongRole = JSON.parse(readFileSync(genesisPath, "utf8")) as ReturnType<typeof genesis>;
      wrongRole.genesis.evidence[0].role = "semantic-fixture";
      wrongRole.genesis.evidence[0].sha256 = sha256Bytes(readFileSync(resolve(repositoryRoot, exactCapturePath)));
      writeFileSync(genesisPath, json(wrongRole), "utf8");
      assert.throws(() => verifier.verifyLaneTransitionSet(root), /roles/u);
      writeFixtureSet(root, mod, [first, second]);

      const wrongPath = JSON.parse(readFileSync(genesisPath, "utf8")) as ReturnType<typeof genesis>;
      wrongPath.genesis.evidence[0].path = "test/contracts/dsl/reductions/missing.capture.json";
      writeFileSync(genesisPath, json(wrongPath), "utf8");
      assert.throws(() => verifier.verifyLaneTransitionSet(root), /genesis/u);
      writeFixtureSet(root, mod, [first, second]);

      const snapshotPath = join(
        root,
        "test",
        "contracts",
        "dsl",
        "lane-transitions",
        "genesis-perf-budget.json",
      );
      const snapshot = JSON.parse(readFileSync(snapshotPath, "utf8")) as {
        contracts: { laneFileCount: number };
      };
      snapshot.contracts.laneFileCount += 1;
      const snapshotBytes = json(snapshot);
      writeFileSync(snapshotPath, snapshotBytes, "utf8");
      const mutatedGenesis = JSON.parse(readFileSync(genesisPath, "utf8")) as ReturnType<typeof genesis>;
      mutatedGenesis.genesis.evidence[1].sha256 = sha256Bytes(snapshotBytes);
      writeFileSync(genesisPath, json(mutatedGenesis), "utf8");
      assert.throws(() => verifier.verifyLaneTransitionSet(root), /laneFileCount/u);
      writeFixtureSet(root, mod, [first, second]);

      rmSync(join(root, exactCapturePath), { force: true });
      assert.throws(() => verifier.verifyLaneTransitionSet(root), /evidence/u);
      writeFileSync(
        join(root, exactCapturePath),
        readFileSync(resolve(repositoryRoot, exactCapturePath)),
      );

      writeFileSync(join(root, exactCapturePath), "changed evidence\n", "utf8");
      assert.throws(() => verifier.verifyLaneTransitionSet(root), /evidence/u);
      writeFileSync(
        join(root, exactCapturePath),
        readFileSync(resolve(repositoryRoot, exactCapturePath)),
      );

      const firstPath = join(root, first.transition.capture.path);
      const tampered = JSON.parse(readFileSync(firstPath, "utf8")) as typeof first;
      tampered.transition.delta.measuredSpawns = -11;
      writeFileSync(firstPath, json(tampered), "utf8");
      assert.throws(() => verifier.verifyLaneTransitionSet(root), /sha256/u);
      writeFileSync(firstPath, json(first), "utf8");

      const wrongLedgerHash = JSON.parse(readFileSync(firstPath, "utf8")) as typeof first;
      wrongLedgerHash.transition.removedLedger.sha256 = "0".repeat(64);
      wrongLedgerHash.transition.capture.sha256 = mod.hashLaneTransition(wrongLedgerHash);
      writeFileSync(firstPath, json(wrongLedgerHash), "utf8");
      assert.throws(() => verifier.verifyLaneTransitionSet(root), /removedLedger sha256/u);
      writeFileSync(firstPath, json(first), "utf8");

      const wrongLedgerFile = JSON.parse(readFileSync(firstPath, "utf8")) as typeof first;
      wrongLedgerFile.transition.removedLedger.file = "test/contracts/wrong-ledger-file.test.ts";
      wrongLedgerFile.transition.capture.sha256 = mod.hashLaneTransition(wrongLedgerFile);
      writeFileSync(firstPath, json(wrongLedgerFile), "utf8");
      assert.throws(() => verifier.verifyLaneTransitionSet(root), /removed ledger.files/u);
      writeFileSync(firstPath, json(first), "utf8");

      const wrongLedgerSpawns = JSON.parse(readFileSync(firstPath, "utf8")) as typeof first;
      wrongLedgerSpawns.transition.removedLedger.spawns += 1;
      wrongLedgerSpawns.transition.capture.sha256 = mod.hashLaneTransition(wrongLedgerSpawns);
      writeFileSync(firstPath, json(wrongLedgerSpawns), "utf8");
      assert.throws(() => verifier.verifyLaneTransitionSet(root), /removedLedger spawns/u);
      writeFileSync(firstPath, json(first), "utf8");

      const wrongLedgerTests = JSON.parse(readFileSync(firstPath, "utf8")) as typeof first;
      wrongLedgerTests.transition.removedLedger.tests += 1;
      wrongLedgerTests.transition.capture.sha256 = mod.hashLaneTransition(wrongLedgerTests);
      writeFileSync(firstPath, json(wrongLedgerTests), "utf8");
      assert.throws(() => verifier.verifyLaneTransitionSet(root), /removedLedger spawns and tests/u);
      writeFileSync(firstPath, json(first), "utf8");

      const forgedRunner = JSON.parse(readFileSync(firstPath, "utf8")) as typeof first;
      const retainedRunner = forgedRunner.transition.preRunner.files.find(
        (file) => file.file !== forgedRunner.transition.support.removedFile,
      );
      assert.ok(retainedRunner);
      retainedRunner.gitSpawns += 1;
      retainedRunner.gitCallCount += 1;
      forgedRunner.transition.preRunner.totals.parent += 1;
      const retainedPostRunner = forgedRunner.transition.postRunner.files.find(
        (file) => file.file === retainedRunner.file,
      );
      assert.ok(retainedPostRunner);
      retainedPostRunner.gitSpawns += 1;
      retainedPostRunner.gitCallCount += 1;
      forgedRunner.transition.postRunner.totals.parent += 1;
      forgedRunner.transition.capture.sha256 = mod.hashLaneTransition(forgedRunner);
      writeFileSync(firstPath, json(forgedRunner), "utf8");
      assertThrowsCode(
        () => verifier.verifyLaneTransitionSet(root),
        "LANE_TRANSITION_VERIFY_RUNNER_CHAIN",
      );
      writeFileSync(firstPath, json(first), "utf8");

      const forgedLedger = JSON.parse(readFileSync(firstPath, "utf8")) as typeof first;
      const forgedLedgerPath = join(root, forgedLedger.transition.removedLedger.path);
      const forgedLedgerRaw = JSON.parse(readFileSync(forgedLedgerPath, "utf8")) as {
        laneSpawns: number;
        files: Record<string, { spawns: number; tests: number }>;
      };
      const retainedLedgerFile = Object.keys(forgedLedgerRaw.files).find(
        (file) => file !== forgedLedger.transition.support.removedFile,
      );
      assert.ok(retainedLedgerFile);
      forgedLedgerRaw.files[retainedLedgerFile].spawns += 1;
      forgedLedgerRaw.laneSpawns += 1;
      const forgedLedgerBytes = json(forgedLedgerRaw);
      writeFileSync(forgedLedgerPath, forgedLedgerBytes, "utf8");
      forgedLedger.transition.removedLedger.sha256 = sha256Bytes(forgedLedgerBytes);
      forgedLedger.transition.removedLedger.bytes = Buffer.byteLength(forgedLedgerBytes);
      forgedLedger.transition.capture.sha256 = mod.hashLaneTransition(forgedLedger);
      writeFileSync(firstPath, json(forgedLedger), "utf8");
      assertThrowsCode(
        () => verifier.verifyLaneTransitionSet(root),
        "LANE_TRANSITION_VERIFY_LEDGER_CHAIN",
      );
      writeFixtureSet(root, mod, [first, second]);

      writeFixtureSet(root, mod, [first], {
        attributedSpawns: 900,
        measuredSpawns: 893,
        descendantSpawns: 27,
        tests: 82,
        files: 48,
      });
      const liveLedgerPath = join(root, "test", "contracts", "ledger.json");
      const liveLedger = JSON.parse(readFileSync(liveLedgerPath, "utf8")) as {
        laneSpawns: number;
        files: Record<string, { spawns: number; tests: number }>;
      };
      const donor = Object.keys(liveLedger.files).find((file) => liveLedger.files[file].spawns > 0);
      const receiver = Object.keys(liveLedger.files).find((file) => file !== donor);
      assert.ok(donor);
      assert.ok(receiver);
      liveLedger.files[donor].spawns -= 1;
      liveLedger.files[receiver].spawns += 1;
      writeFileSync(liveLedgerPath, json(liveLedger), "utf8");
      assertThrowsCode(
        () => verifier.verifyLaneTransitionSet(root),
        "LANE_TRANSITION_VERIFY_LEDGER_CHAIN",
      );
      writeFixtureSet(root, mod, [first, second]);

      writeFixtureSet(root, mod, [first, second], {
        attributedSpawns: 875,
        measuredSpawns: 869,
        descendantSpawns: 27,
        tests: 81,
        files: 47,
      });
      assertThrowsCode(
        () => verifier.verifyLaneTransitionSet(root),
        "LANE_TRANSITION_VERIFY_LEDGER_CHAIN",
      );

      rmSync(join(root, "test", "contracts", "dsl", "lane-transitions"), {
        recursive: true,
        force: true,
      });
      writeFixtureSet(root, mod, [], {
        attributedSpawns: 876,
        measuredSpawns: 869,
        descendantSpawns: 27,
        tests: 81,
        files: 47,
      });
      assert.throws(() => verifier.verifyLaneTransitionSet(root), /fold|support/u);
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });

  it("requires canonical genesis when live ledger and performance budget exist", async () => {
    const verifier = await verifierModule();
    const root = createScratchRoot("lane-transition-missing-genesis");
    try {
      assert.doesNotThrow(() => verifier.verifyLaneTransitionSet(root));
      mkdirSync(join(root, "test", "contracts"), { recursive: true });
      mkdirSync(join(root, "test"), { recursive: true });
      writeFileSync(
        join(root, "test", "contracts", "ledger.json"),
        json({ laneSpawns: 0, files: {} }),
        "utf8",
      );
      writeFileSync(
        join(root, "test", "perf-budgets.json"),
        json({
          contracts: {
            laneSpawnBaseline: 0,
            ceilingRaises: [],
            laneFileCount: 0,
            laneDescendantSpawns: 0,
          },
        }),
        "utf8",
      );
      assert.throws(() => verifier.verifyLaneTransitionSet(root), /genesis is required/u);
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });

  it("rejects reviewed raises and baseline ratchets that do not match the fold", async () => {
    const mod = await laneTransitionModule();
    const verifier = await verifierModule();
    const first = palSidecar(
      mod,
      "interlock-raw-commit-into-uninit",
      "interlock-raw-commit",
      interlockRemovedFile,
      { attributedSpawns: -10, measuredSpawns: -10, descendantSpawns: 0, tests: -1, files: -1 },
    );
    const second = palSidecar(
      mod,
      "pal-consumer-exit",
      "pal-consumer",
      palRelocationRemovedFile,
      { attributedSpawns: -24, measuredSpawns: -24, descendantSpawns: 0, tests: -1, files: -1 },
    );
    const root = createScratchRoot("lane-transition-raises");
    try {
      writeFixtureSet(root, mod, [first, second]);
      const perfPath = join(root, "test", "perf-budgets.json");
      const perf = JSON.parse(readFileSync(perfPath, "utf8")) as {
        contracts: {
          laneSpawnBaseline: number;
          ceilingRaises: Array<{ spawns: number; date: string; reason: string; approver: string }>;
          laneFileCount: number;
          laneDescendantSpawns: number;
        };
      };
      perf.contracts.ceilingRaises.push({
        spawns: 5,
        date: "2026-08-07",
        reason: "reviewed fixture growth",
        approver: "Marcus Markiewicz",
      });
      writeFileSync(perfPath, json(perf), "utf8");
      assert.throws(() => verifier.verifyLaneTransitionSet(root), /fold/u);

      perf.contracts.ceilingRaises.pop();
      perf.contracts.laneSpawnBaseline += 5;
      writeFileSync(perfPath, json(perf), "utf8");
      assert.throws(() => verifier.verifyLaneTransitionSet(root), /fold/u);
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });

  it("rejects runner locality drift, additions, retained mutation, and net-zero swaps", async () => {
    const mod = await laneTransitionModule();
    const verifier = await verifierModule();
    const transition = palSidecar(
      mod,
      "pal-consumer-exit",
      "pal-consumer",
      palRelocationRemovedFile,
      { attributedSpawns: -24, measuredSpawns: -24, descendantSpawns: 0, tests: -1, files: -1 },
    );
    const root = createScratchRoot("lane-transition-locality");
    try {
      writeFixtureSet(root, mod, [transition], {
        attributedSpawns: 886,
        measuredSpawns: 879,
        descendantSpawns: 27,
        tests: 82,
        files: 48,
      });
      assert.doesNotThrow(() => verifier.verifyLaneTransitionSet(root));
      const transitionPath = join(root, transition.transition.capture.path);
      const baselineTransition = JSON.parse(readFileSync(transitionPath, "utf8")) as typeof transition;
      const writeMutated = (mutate: (value: typeof transition) => void, rehash = true): void => {
        const value = structuredClone(baselineTransition);
        mutate(value);
        if (rehash) {
          value.transition.capture.sha256 = mod.hashLaneTransition(value);
        }
        writeFileSync(transitionPath, json(value), "utf8");
      };

      writeMutated((value) => {
        value.transition.postRunner.totals.parent += 1;
      }, false);
      assert.throws(() => verifier.verifyLaneTransitionSet(root), /totals/u);

      writeMutated((value) => {
        value.transition.postRunner.files.push({
          file: "test/contracts/added-after-genesis.test.ts",
          gitSpawns: 0,
          descendantGitSpawns: 0,
          tests: 0,
          gitCallCount: 0,
        });
        value.transition.postRunner.totals.files += 1;
      });
      assert.throws(() => verifier.verifyLaneTransitionSet(root), /added file/u);

      writeMutated((value) => {
        const retained = value.transition.postRunner.files.find(
          (file) => file.file !== value.transition.support.removedFile,
        );
        assert.ok(retained);
        retained.gitSpawns += 1;
        retained.gitCallCount += 1;
        value.transition.postRunner.totals.parent += 1;
      });
      assert.throws(() => verifier.verifyLaneTransitionSet(root), /mutates retained/u);

      writeMutated((value) => {
        const retained = value.transition.postRunner.files.find(
          (file) => file.file !== value.transition.support.removedFile,
        );
        assert.ok(retained);
        retained.gitSpawns += 24;
        retained.gitCallCount += 24;
        value.transition.postRunner.totals.parent += 24;
      });
      assert.throws(() => verifier.verifyLaneTransitionSet(root), /mutates retained/u);
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });

  it("fails closed for post-genesis contract additions", async () => {
    const mod = await laneTransitionModule();
    const verifier = await verifierModule();
    const transition = palSidecar(
      mod,
      "pal-consumer-exit",
      "pal-consumer",
      palRelocationRemovedFile,
      { attributedSpawns: -24, measuredSpawns: -24, descendantSpawns: 0, tests: -1, files: -1 },
    );
    const root = createScratchRoot("lane-transition-addition");
    try {
      writeFixtureSet(root, mod, [transition], {
        attributedSpawns: 886,
        measuredSpawns: 879,
        descendantSpawns: 27,
        tests: 82,
        files: 48,
      });
      const ledgerPath = join(root, "test", "contracts", "ledger.json");
      const ledger = JSON.parse(readFileSync(ledgerPath, "utf8")) as {
        laneSpawns: number;
        files: Record<string, { spawns: number; tests: number }>;
      };
      ledger.files["test/contracts/added-after-genesis.test.ts"] = { spawns: 1, tests: 1 };
      ledger.laneSpawns += 1;
      writeFileSync(ledgerPath, json(ledger), "utf8");
      assert.throws(() => verifier.verifyLaneTransitionSet(root), /exit-only/u);
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });

  it("captures an interlock transition without authored counts or hashes", async () => {
    const mod = await laneTransitionModule();
    const capture = await captureModule();
    const verifier = await verifierModule();
    const root = createScratchRoot("lane-transition-exact-capture");
    const lifecycleId = "synthetic-exact-exit";
    const removedContractId = "synthetic-exact-contract";
    const removedFile = "test/contracts/synthetic-removed.test.ts";
    const reductionPath = "test/contracts/dsl/reductions/synthetic-exact.capture.json";
    const output = "test/contracts/dsl/lane-transitions/synthetic-exact.transition.json";
    try {
      mkdirSync(join(root, "reports"), { recursive: true });
      mkdirSync(join(root, "test", "contracts", "dsl", "reductions"), { recursive: true });
      const preRaw = runnerReport({
        [removedFile]: { spawns: 10, tests: 1, descendantSpawns: 2, gitCallCount: 8 },
        "test/contracts/synthetic-kept.test.ts": { spawns: 4, tests: 1 },
      });
      const postRaw = runnerReport({
        "test/contracts/synthetic-kept.test.ts": { spawns: 4, tests: 1 },
      });
      const preLedgerRaw = ledgerRaw({
        [removedFile]: { spawns: 10, tests: 1 },
        "test/contracts/synthetic-kept.test.ts": { spawns: 4, tests: 1 },
      });
      writeFileSync(join(root, "reports", "pre.json"), preRaw, "utf8");
      writeFileSync(join(root, "reports", "post.json"), postRaw, "utf8");
      writeFileSync(join(root, "reports", "pre-ledger.json"), preLedgerRaw, "utf8");
      const reduction = syntheticReductionCapture(
        lifecycleId,
        removedContractId,
        removedFile,
        reductionPath,
        { spawns: -10, tests: -1, files: -1 },
      );
      writeFileSync(join(root, reductionPath), json(reduction), "utf8");
      const result = capture.captureContractLaneTransition({
        kind: "exact-prefix",
        preRunnerReport: "reports/pre.json",
        postRunnerReport: "reports/post.json",
        preLedger: "reports/pre-ledger.json",
        lifecycleId,
        removedContractId,
        removedFile,
        semanticEvidence: [{ role: "exact-prefix-capture", path: reductionPath }],
        output,
        root,
        force: true,
      });
      assert.throws(
        () => capture.parseArgs([
          "--kind",
          "exact-prefix",
          "--pre-runner-report",
          "reports/pre.json",
          "--post-runner-report",
          "reports/post.json",
          "--removed-contract-id",
          removedContractId,
          "--removed-file",
          removedFile,
          "--semantic-evidence",
          `exact-prefix-capture=${reductionPath}`,
          "--output",
          output,
          "--lifecycle-id",
          lifecycleId,
          "--force",
        ]),
        /CAPTURE_LANE_TRANSITION_CLI: preLedger is required/u,
      );
      assert.throws(
        () => capture.captureContractLaneTransition(({
          kind: "exact-prefix",
          preRunnerReport: "reports/pre.json",
          postRunnerReport: "reports/post.json",
          lifecycleId,
          removedContractId,
          removedFile,
          semanticEvidence: [{ role: "exact-prefix-capture", path: reductionPath }],
          output,
          root,
          force: true,
        } as unknown) as Parameters<typeof capture.captureContractLaneTransition>[0]),
        /pre ledger|preLedger/u,
      );
      assert.deepEqual(result.transition.delta, {
        attributedSpawns: -10,
        measuredSpawns: -10,
        descendantSpawns: -2,
        tests: -1,
        files: -1,
      });
      assert.equal(result.transition.semanticEvidence[0].sha256, reduction.proof.capture.sha256);
      assert.equal(result.transition.preRunner.original.sha256, sha256Bytes(preRaw));
      assert.equal(result.transition.removedLedger.sha256, sha256Bytes(preLedgerRaw));
      assert.equal(result.transition.removedLedger.spawns, 10);
      assert.deepEqual(
        mod.foldLaneTransitions(genesis(mod, {
          attributedSpawns: 10,
          measuredSpawns: 10,
          descendantSpawns: 2,
          tests: 1,
          files: 1,
        }), [result]),
        {
          attributedSpawns: 0,
          measuredSpawns: 0,
          descendantSpawns: 0,
          tests: 0,
          files: 0,
        },
      );
      assert.equal("raw" in result.transition.preRunner, false);
      assert.equal("raw" in result.transition.postRunner, false);
      assert.equal(mod.hashLaneTransition(result), result.transition.capture.sha256);
      assert.ok(existsSync(join(root, output)));
      const wrongDescendant = structuredClone(result);
      wrongDescendant.transition.delta.descendantSpawns = 0;
      wrongDescendant.transition.capture.sha256 = mod.hashLaneTransition(wrongDescendant);
      writeFileSync(join(root, output), json(wrongDescendant), "utf8");
      assert.throws(() => verifier.verifyLaneTransitionSidecar(output, root), /runner evidence/u);
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });

  it("captures a PAL relocation with a removed contract snapshot and required roles", async () => {
    const mod = await laneTransitionModule();
    const capture = await captureModule();
    const root = createScratchRoot("lane-transition-pal-capture");
    const output = "test/contracts/dsl/lane-transitions/pal.transition.json";
    try {
      mkdirSync(join(root, "test-results"), { recursive: true });
      mkdirSync(join(root, "test", "contracts", "dsl"), { recursive: true });
      mkdirSync(join(root, "test", "contracts"), { recursive: true });
      const removedFile = palRelocationRemovedFile;
      const manifest = {
        schemaVersion: 1,
        contracts: [
          {
            id: "pal-consumer",
            source: { file: removedFile, test: "moves to PAL" },
            steps: [
              {
                id: "pal-step",
                category: "asserted",
                source: { file: removedFile, line: 1, evidence: "pal" },
                fixtureId: "pal-fixture",
                parameters: [],
                facets: ["pal"],
                dependsOn: [],
                obligations: ["same observable"],
              },
            ],
          },
        ],
      };
      writeFileSync(join(root, "pre-manifest.json"), json(manifest), "utf8");
      writeFileSync(join(root, "pre.json"), runnerReport({
        [removedFile]: { spawns: 10, tests: 1 },
        "kept.test.ts": { spawns: 1, tests: 1 },
      }), "utf8");
      writeFileSync(join(root, "post.json"), runnerReport({
        "kept.test.ts": { spawns: 1, tests: 1 },
      }), "utf8");
      const preLedgerRaw = ledgerRaw({
        [removedFile]: { spawns: 12, tests: 1 },
        "kept.test.ts": { spawns: 1, tests: 1 },
      });
      writeFileSync(join(root, "pre-ledger.json"), preLedgerRaw, "utf8");
      const palEvidence = [
        { role: "replacement-component", path: "test/component/replacement-component.test.ts" },
        {
          role: "residual-real-git-boundary",
          path: "test/contracts/diff/residual-real-git-boundary.test.ts",
        },
        { role: "relocation-oracle", path: "test/unit/relocation-oracle.test.ts" },
      ];
      for (const evidence of palEvidence) {
        mkdirSync(join(root, evidence.path, ".."), { recursive: true });
        writeFileSync(join(root, evidence.path), `${evidence.role}\n`, "utf8");
      }
      writeFileSync(
        join(root, "test", "contracts", "ledger.json"),
        json({ laneSpawns: 1, files: { "kept.test.ts": { spawns: 1, tests: 1 } } }),
        "utf8",
      );
      const result = capture.captureContractLaneTransition({
        kind: "pal-relocation",
        preRunnerReport: "pre.json",
        postRunnerReport: "post.json",
        preLedger: "pre-ledger.json",
        lifecycleId: "pal-consumer-exit",
        removedContractId: "pal-consumer",
        removedFile,
        removedManifest: "pre-manifest.json",
        semanticEvidence: palEvidence,
        output,
        root,
      });
      assert.equal(result.transition.kind, "pal-relocation");
      assert.equal(result.transition.removedContract?.id, "pal-consumer");
      assert.deepEqual(result.transition.delta, {
        attributedSpawns: -12,
        measuredSpawns: -10,
        descendantSpawns: 0,
        tests: -1,
        files: -1,
      });
      assert.deepEqual(
        mod.foldLaneTransitions(genesis(mod, {
          attributedSpawns: 12,
          measuredSpawns: 10,
          descendantSpawns: 0,
          tests: 1,
          files: 1,
        }), [result]),
        {
          attributedSpawns: 0,
          measuredSpawns: 0,
          descendantSpawns: 0,
          tests: 0,
          files: 0,
        },
      );
      assert.equal(mod.hashLaneTransition(result), result.transition.capture.sha256);
      assert.throws(
        () => capture.captureContractLaneTransition({
          kind: "pal-relocation",
          preRunnerReport: "pre.json",
          postRunnerReport: "post.json",
          preLedger: "pre-ledger.json",
          lifecycleId: "pal-consumer-bad-evidence",
          removedContractId: "pal-consumer",
          removedFile,
          removedManifest: "pre-manifest.json",
          semanticEvidence: [
            { role: "replacement-component", path: "replacement-component.txt" },
            palEvidence[1],
            palEvidence[2],
          ],
          output,
          root,
          force: true,
        }),
        /replacement-component/u,
      );
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });

  it("rejects PAL role, snapshot, attributed, reintroduction, and support-swap mutations", async () => {
    const mod = await laneTransitionModule();
    const verifier = await verifierModule();
    const transition = palSidecar(
      mod,
      "pal-consumer-exit",
      "pal-consumer",
      palRelocationRemovedFile,
      { attributedSpawns: -24, measuredSpawns: -24, descendantSpawns: 0, tests: -1, files: -1 },
    );
    const root = createScratchRoot("lane-transition-pal-verify");
    try {
      writeFixtureSet(root, mod, [transition], {
        attributedSpawns: 886,
        measuredSpawns: 879,
        descendantSpawns: 27,
        tests: 82,
        files: 48,
      });
      mkdirSync(join(root, "test", "contracts", "dsl", "manifests"), {
        recursive: true,
      });
      writeFileSync(
        join(root, "test", "contracts", "dsl", "manifests", "live.manifest.json"),
        json({ schemaVersion: 1, contracts: [] }),
        "utf8",
      );
      assert.doesNotThrow(() => verifier.verifyLaneTransitionSet(root));

      const transitionPath = join(root, transition.transition.capture.path);
      const wrongRole = structuredClone(transition);
      wrongRole.transition.semanticEvidence =
        wrongRole.transition.semanticEvidence.slice(0, 2);
      writeFileSync(transitionPath, json(wrongRole), "utf8");
      assert.throws(() => verifier.verifyLaneTransitionSet(root), /roles/u);

      for (const [role, path, expected] of [
        ["replacement-component", "test/unit/replacement.test.ts", /replacement-component/u],
        ["residual-real-git-boundary", "test/component/residual.test.ts", /residual-real-git-boundary/u],
        ["relocation-oracle", "test/contracts/diff/oracle.test.ts", /relocation-oracle/u],
      ] as const) {
        const smuggled = structuredClone(transition);
        const evidence = smuggled.transition.semanticEvidence.find((item) => item.role === role);
        assert.ok(evidence);
        evidence.path = path;
        writeFileSync(transitionPath, json(smuggled), "utf8");
        assert.throws(() => verifier.verifyLaneTransitionSet(root), expected);
      }

      const snapshotTamper = structuredClone(transition);
      snapshotTamper.transition.removedContract!.id = "other";
      writeFileSync(transitionPath, json(snapshotTamper), "utf8");
      assert.throws(() => verifier.verifyLaneTransitionSet(root), /sha256/u);

      const attributedMismatch = structuredClone(transition);
      attributedMismatch.transition.delta.attributedSpawns = -23;
      attributedMismatch.transition.capture.sha256 = mod.hashLaneTransition(attributedMismatch);
      writeFileSync(transitionPath, json(attributedMismatch), "utf8");
      assert.throws(() => verifier.verifyLaneTransitionSet(root), /attributed/u);
      writeFileSync(transitionPath, json(transition), "utf8");

      writeFixtureSet(root, mod, [transition], {
        attributedSpawns: 886,
        measuredSpawns: 879,
        descendantSpawns: 27,
        tests: 82,
        files: 48,
      });
      const ledger = JSON.parse(
        readFileSync(join(root, "test", "contracts", "ledger.json"), "utf8"),
      ) as { files: Record<string, { spawns: number; tests: number }>; laneSpawns: number };
      ledger.files[palRelocationRemovedFile] = { spawns: 0, tests: 0 };
      writeFileSync(join(root, "test", "contracts", "ledger.json"), json(ledger), "utf8");
      assert.throws(() => verifier.verifyLaneTransitionSet(root), /removed file/u);

      writeFixtureSet(root, mod, [transition], {
        attributedSpawns: 886,
        measuredSpawns: 879,
        descendantSpawns: 27,
        tests: 82,
        files: 48,
      });
      writeFileSync(
        join(root, "test", "contracts", "dsl", "manifests", "live.manifest.json"),
        json({
          schemaVersion: 1,
          contracts: [{
            id: "pal-consumer",
            source: {
              file: palRelocationRemovedFile,
              test: "reintroduced",
            },
            steps: [],
          }],
        }),
        "utf8",
      );
      assert.throws(() => verifier.verifyLaneTransitionSet(root), /removed contract/u);

      writeFileSync(
        join(root, "test", "contracts", "dsl", "manifests", "live.manifest.json"),
        json({ schemaVersion: 1, contracts: [] }),
        "utf8",
      );
      const supportSwap = structuredClone(transition);
      supportSwap.transition.support.removedContractId = "other";
      supportSwap.transition.support.removedFile = "test/contracts/other.test.ts";
      supportSwap.transition.capture.sha256 = mod.hashLaneTransition(supportSwap);
      writeFileSync(transitionPath, json(supportSwap), "utf8");
      assert.throws(() => verifier.verifyLaneTransitionSet(root), /support/u);
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });
});

describe("lane-checkpoint/v1 and shared-oracle refresh (wave 1)", () => {
  it("validates and hashes lane-checkpoint/v1 with optional gap attribution", async () => {
    const mod = await laneTransitionModule();
    assert.equal(mod.LANE_CHECKPOINT_TYPE, "lane-checkpoint/v1");

    const unsigned = {
      schemaVersion: 1 as const,
      generatedAt: "2026-04-08T00:00:00.000Z",
      checkpoint: {
        type: "lane-checkpoint/v1" as const,
        lifecycleId: "checkpoint-gap-869-to-835",
        capture: {
          path: "test/contracts/dsl/lane-transitions/gap-869-to-835.checkpoint.json",
          sha256: "0".repeat(64),
        },
        predecessors: [
          {
            kind: "lane-transition" as const,
            lifecycleId: "pal-relocate-diff-batched-attribution",
            path:
              "test/contracts/dsl/lane-transitions/diff-batched-attribution-to-memory-pal.transition.json",
            sha256: "a".repeat(64),
          },
        ],
        frontier: {
          attributedSpawns: 835,
          measuredSpawns: 835,
          descendantSpawns: 27,
          tests: 81,
          files: 47,
          raiseSum: 0,
        },
        gapAttribution: {
          path: "test/contracts/dsl/lane-transitions/gap-869-to-835.attribution.json",
          sha256: "b".repeat(64),
        },
      },
    };
    const digest = mod.hashLaneCheckpoint(unsigned);
    const sealed = {
      ...unsigned,
      checkpoint: {
        ...unsigned.checkpoint,
        capture: {
          ...unsigned.checkpoint.capture,
          sha256: digest,
        },
      },
    };
    const validated = mod.validateLaneCheckpoint(sealed);
    assert.equal(validated.checkpoint.capture.sha256, digest);
    mod.assertLaneCheckpointHash(validated);
    assert.equal(validated.checkpoint.frontier.raiseSum, 0);
    assert.equal(
      validated.checkpoint.gapAttribution?.path,
      "test/contracts/dsl/lane-transitions/gap-869-to-835.attribution.json",
    );

    assert.throws(
      () =>
        mod.validateLaneCheckpoint({
          ...sealed,
          checkpoint: { ...sealed.checkpoint, type: "lane-transition/v1" },
        }),
      /LANE_CHECKPOINT_INPUT|type/u,
    );
    assert.throws(
      () =>
        mod.validateLaneCheckpoint({
          ...sealed,
          checkpoint: { ...sealed.checkpoint, predecessors: [] },
        }),
      /predecessors/u,
    );
  });

  it("refreshLaneTransitionEvidenceHash updates only evidence sha and capture hash", async () => {
    const mod = await laneTransitionModule();
    const transitionPath = join(
      repositoryRoot,
      "test/contracts/dsl/lane-transitions/diff-batched-attribution-to-memory-pal.transition.json",
    );
    const original = mod.validateLaneTransition(
      JSON.parse(readFileSync(transitionPath, "utf8")),
    );
    const oraclePath = "test/unit/no-scenario-in-contracts.test.ts";
    const beforeOracle = original.transition.semanticEvidence.find(
      (item) => item.path === oraclePath,
    );
    assert.ok(beforeOracle, "diff-batched sidecar must pin relocation-oracle path");
    const beforeCapture = original.transition.capture.sha256;
    const beforeDelta = structuredClone(original.transition.delta);
    const beforePre = structuredClone(original.transition.preRunner);
    const beforePost = structuredClone(original.transition.postRunner);
    const beforeLifecycle = original.transition.lifecycleId;

    const nextOracleSha = "c".repeat(64);
    const refreshed = mod.refreshLaneTransitionEvidenceHash(
      original,
      oraclePath,
      nextOracleSha,
    );
    assert.notEqual(refreshed.transition.capture.sha256, beforeCapture);
    assert.equal(refreshed.transition.capture.sha256, mod.hashLaneTransition(refreshed));
    const afterOracle = refreshed.transition.semanticEvidence.find(
      (item) => item.path === oraclePath,
    );
    assert.equal(afterOracle?.sha256, nextOracleSha);
    assert.deepEqual(refreshed.transition.delta, beforeDelta);
    assert.deepEqual(refreshed.transition.preRunner, beforePre);
    assert.deepEqual(refreshed.transition.postRunner, beforePost);
    assert.equal(refreshed.transition.lifecycleId, beforeLifecycle);
    for (const item of refreshed.transition.semanticEvidence) {
      if (item.path === oraclePath) {
        continue;
      }
      const prior = original.transition.semanticEvidence.find((entry) => entry.path === item.path);
      assert.equal(item.sha256, prior?.sha256);
    }
    mod.assertLaneTransitionHash(refreshed);
  });

  it("gap-869-to-835 attribution fileDeltaSum equals parentDelta (-34)", () => {
    const path = join(
      repositoryRoot,
      "test/contracts/dsl/lane-transitions/gap-869-to-835.attribution.json",
    );
    const attribution = JSON.parse(readFileSync(path, "utf8")) as {
      parentDelta: number;
      fileDeltas: Array<{ delta: number }>;
      sumCheck: { fileDeltaSum: number; equalsParentDelta: boolean };
      from: { totals: { parent: number } };
      to: { totals: { parent: number } };
    };
    const fileDeltaSum = attribution.fileDeltas.reduce((sum, row) => sum + row.delta, 0);
    assert.equal(attribution.parentDelta, -34);
    assert.equal(fileDeltaSum, -34);
    assert.equal(attribution.sumCheck.fileDeltaSum, fileDeltaSum);
    assert.equal(attribution.sumCheck.equalsParentDelta, true);
    assert.equal(
      attribution.to.totals.parent - attribution.from.totals.parent,
      attribution.parentDelta,
    );
  });

  it("captures lane-checkpoint/v1 roundtrip and refuses overwrite without force", async () => {
    const capture = await import("../../scripts/capture-contract-lane-checkpoint.js");
    const output =
      "test/contracts/dsl/lane-transitions/_tmp-capture-roundtrip.checkpoint.json";
    const absolute = join(repositoryRoot, output);
    try {
      if (existsSync(absolute)) {
        rmSync(absolute, { force: true });
      }
      const sealed = capture.captureContractLaneCheckpoint({
        lifecycleId: "checkpoint-capture-roundtrip",
        output,
        predecessors: [
          {
            kind: "lane-transition",
            lifecycleId: "pal-relocate-diff-batched-attribution",
            path:
              "test/contracts/dsl/lane-transitions/diff-batched-attribution-to-memory-pal.transition.json",
          },
        ],
        frontier: {
          attributedSpawns: 835,
          measuredSpawns: 835,
          descendantSpawns: 27,
          tests: 81,
          files: 47,
        },
        gapAttributionPath:
          "test/contracts/dsl/lane-transitions/gap-869-to-835.attribution.json",
        force: true,
        root: repositoryRoot,
      });
      assert.equal(sealed.checkpoint.type, "lane-checkpoint/v1");
      assert.equal(sealed.checkpoint.capture.sha256.length, 64);
      assert.equal(existsSync(absolute), true);
      assert.throws(
        () =>
          capture.captureContractLaneCheckpoint({
            lifecycleId: "checkpoint-capture-roundtrip",
            output,
            predecessors: [
              {
                kind: "lane-transition",
                lifecycleId: "pal-relocate-diff-batched-attribution",
                path:
                  "test/contracts/dsl/lane-transitions/diff-batched-attribution-to-memory-pal.transition.json",
              },
            ],
            frontier: {
              attributedSpawns: 835,
              measuredSpawns: 835,
              descendantSpawns: 27,
              tests: 81,
              files: 47,
            },
            root: repositoryRoot,
          }),
        /CAPTURE_LANE_CHECKPOINT_EXISTS|exists/u,
      );
    } finally {
      if (existsSync(absolute)) {
        rmSync(absolute, { force: true });
      }
    }
  });

  it("rejects checkpoint hash and gap sum mutations on the standing set", async () => {
    const verifier = await verifierModule();
    const checkpointPath = join(
      repositoryRoot,
      "test/contracts/dsl/lane-transitions/gap-869-to-835.checkpoint.json",
    );
    const original = readFileSync(checkpointPath, "utf8");
    try {
      const tampered = JSON.parse(original) as {
        checkpoint: { capture: { sha256: string } };
      };
      tampered.checkpoint.capture.sha256 = "0".repeat(64);
      writeFileSync(checkpointPath, json(tampered), "utf8");
      assert.throws(
        () => verifier.verifyLaneTransitionSet(repositoryRoot),
        /LANE_CHECKPOINT_VERIFY_HASH|does not match/u,
      );
    } finally {
      writeFileSync(checkpointPath, original, "utf8");
    }
    assert.doesNotThrow(() => verifier.verifyLaneTransitionSet(repositoryRoot));
  });
});
