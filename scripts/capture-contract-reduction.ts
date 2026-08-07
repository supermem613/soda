import { createHash } from "node:crypto";
import {
  existsSync,
  lstatSync,
  mkdirSync,
  readFileSync,
  realpathSync,
  writeFileSync,
} from "node:fs";
import path from "node:path";
import { pathToFileURL } from "node:url";
import {
  assertSafeRepoRelativePath,
  getRepositoryRoot,
  resolveRepositoryPath,
} from "../test/support/repoRoot.js";
import {
  validateContractManifest,
  type ContractManifest,
  type ContractManifestContract,
} from "../test/contracts/dsl/manifest.js";
import type { NormalizedPilotReport } from "./verify-contract-pilot-parity.js";
import {
  ALIAS_REVIEW,
  REDUCTION_PROOF_TYPE,
  validateMappingFile,
  validateNormalizedPilotReport,
  validateContractReduction,
  hashContractReduction,
  type CaptureInput,
  type ContractReductionCapture,
  type ExactPrefixClaim,
  type MappingFile,
  type ReductionMapping,
  type ReviewedAliasMapping,
  type RunnerReportCapture,
} from "../test/contracts/dsl/reduction.js";

const OUTPUT_DIRECTORY = "test/contracts/dsl/reductions";
const OUTPUT_SUFFIX = ".capture.json";

export interface CaptureContractReductionOptions {
  manifest: string;
  removedBaseline: string;
  survivorBaseline: string;
  runnerReport: string;
  output: string;
  lifecycleId: string;
  removedContractId: string;
  survivorContractId: string;
  mappingFile?: string;
  stepMappings?: ReductionMapping[];
  exactMappings?: ReductionMapping[];
  aliasMappings?: ReviewedAliasMapping[];
  ledgerPath?: string;
  ledgerDelta?: number;
  perfPath?: string;
  perfDelta?: number;
  predecessors?: string[];
  supersedes?: string[];
  force?: boolean;
}

export class CaptureError extends Error {
  readonly code: string;

  constructor(code: string, message: string) {
    super(`${code}: ${message}`);
    this.name = "CaptureError";
    this.code = code;
  }
}

function fail(code: string, message: string): never {
  throw new CaptureError(code, message);
}

function record(value: unknown, description: string): Record<string, unknown> {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    return fail("CAPTURE_INPUT", `${description} must be an object`);
  }
  return value as Record<string, unknown>;
}

function text(value: unknown, description: string): string {
  if (typeof value !== "string" || value.length === 0) {
    return fail("CAPTURE_INPUT", `${description} must be a non-empty string`);
  }
  return value;
}

function identifier(value: unknown, description: string): string {
  const result = text(value, description);
  if (!/^[A-Za-z0-9][A-Za-z0-9._:-]*$/.test(result)) {
    return fail("CAPTURE_INPUT", `${description} must be an identifier`);
  }
  return result;
}

function integer(value: unknown, description: string): number {
  if (
    typeof value !== "number" ||
    !Number.isSafeInteger(value) ||
    value < 0
  ) {
    return fail(
      "CAPTURE_INPUT",
      `${description} must be a finite non-negative safe integer`,
    );
  }
  return value;
}

function pathMessage(error: unknown): string {
  const message = error instanceof Error ? error.message : String(error);
  return message.startsWith("CAPTURE_PATH: ")
    ? message.slice("CAPTURE_PATH: ".length)
    : message;
}

function safePath(value: unknown, description: string): string {
  try {
    return assertSafeRepoRelativePath(value, description);
  } catch (error) {
    return fail("CAPTURE_PATH", pathMessage(error));
  }
}

function isInside(root: string, candidate: string): boolean {
  const relative = path.relative(root, candidate);
  return relative === "" || (
    !relative.startsWith("..") && !path.isAbsolute(relative)
  );
}

function outputPath(
  value: unknown,
  root: string,
): { relative: string; absolute: string } {
  const relative = safePath(value, "output path");
  if (
    !relative.startsWith(`${OUTPUT_DIRECTORY}/`) ||
    !relative.endsWith(OUTPUT_SUFFIX)
  ) {
    return fail(
      "CAPTURE_PATH",
      `output path must be under ${OUTPUT_DIRECTORY} and end ${OUTPUT_SUFFIX}`,
    );
  }
  const absolute = resolveRepositoryPath(relative, root);
  let current = root;
  for (const segment of relative.split("/")) {
    current = path.join(current, segment);
    try {
      if (!lstatSync(current).isSymbolicLink()) {
        continue;
      }
      const resolved = realpathSync(current);
      if (!isInside(root, resolved)) {
        return fail(
          "CAPTURE_PATH",
          `output path escapes the repository through a symbolic link: ${relative}`,
        );
      }
    } catch (error) {
      if (error instanceof CaptureError && error.code === "CAPTURE_PATH") {
        throw error;
      }
      if ((error as NodeJS.ErrnoException).code === "ENOENT") {
        continue;
      }
      return fail(
        "CAPTURE_PATH",
        `cannot inspect output path ${relative}: ${
          error instanceof Error ? error.message : String(error)
        }`,
      );
    }
  }
  return { relative, absolute };
}

function inputBytes(
  value: unknown,
  root: string,
  description: string,
): { input: CaptureInput; bytes: Buffer } {
  const relative = safePath(value, description);
  const absolute = resolveRepositoryPath(relative, root);
  let bytes: Buffer;
  try {
    bytes = readFileSync(absolute);
  } catch (error) {
    return fail(
      "CAPTURE_INPUT",
      `${relative} cannot be read: ${
        error instanceof Error ? error.message : String(error)
      }`,
    );
  }
  return {
    bytes,
    input: {
      path: relative,
      sha256: createHash("sha256").update(bytes).digest("hex"),
      bytes: bytes.length,
      raw: bytes.toString("utf8"),
    },
  };
}

function json(bytes: Buffer, source: string): unknown {
  try {
    return JSON.parse(bytes.toString("utf8")) as unknown;
  } catch (error) {
    return fail(
      "CAPTURE_INPUT",
      `${source} is not valid JSON: ${
        error instanceof Error ? error.message : String(error)
      }`,
    );
  }
}

function baseline(
  bytes: Buffer,
  source: string,
): NormalizedPilotReport {
  let normalized: NormalizedPilotReport;
  try {
    normalized = validateNormalizedPilotReport(json(bytes, source), source);
  } catch (error) {
    return fail(
      "CAPTURE_INPUT",
      `${source} is not an exact normalized pilot report: ${
        error instanceof Error ? error.message : String(error)
      }`,
    );
  }
  if (
    normalized.testCounts.total <= 0 ||
    normalized.testCounts.failed !== 0 ||
    normalized.testCounts.skipped !== 0 ||
    normalized.testCounts.passed !== normalized.testCounts.total
  ) {
    return fail(
      "CAPTURE_BASELINE_LOSS",
      `${source} must be a non-empty zero-loss baseline`,
    );
  }
  if (
    normalized.spawnCounts.parent < 0 ||
    normalized.spawnCounts.descendant < 0
  ) {
    return fail(
      "CAPTURE_BASELINE_LOSS",
      `${source} contains invalid spawn counts`,
    );
  }
  return normalized;
}

interface RunnerFile {
  file: string;
  code: number;
  fail: number;
  gitSpawns: number;
  descendantGitSpawns: number;
  gitCalls: unknown[];
  descendantGitCalls: unknown[];
}

function runnerFile(value: unknown, index: number): RunnerFile {
  const item = record(value, `runner.files[${index}]`);
  const file = safePath(item.file, `runner.files[${index}].file`);
  for (const key of [
    "code",
    "fail",
    "gitSpawns",
    "descendantGitSpawns",
  ]) {
    if (!(key in item)) {
      return fail(
        "CAPTURE_RUNNER_MISSING_FIELD",
        `runner.files[${index}].${key} is required`,
      );
    }
  }
  if (!Array.isArray(item.gitCalls)) {
    return fail(
      "CAPTURE_RUNNER_MISSING_FIELD",
      `runner.files[${index}].gitCalls is required`,
    );
  }
  if (!Array.isArray(item.descendantGitCalls)) {
    return fail(
      "CAPTURE_RUNNER_MISSING_FIELD",
      `runner.files[${index}].descendantGitCalls is required`,
    );
  }
  const result = {
    file,
    code: integer(item.code, `runner.files[${index}].code`),
    fail: integer(item.fail, `runner.files[${index}].fail`),
    gitSpawns: integer(item.gitSpawns, `runner.files[${index}].gitSpawns`),
    descendantGitSpawns: integer(
      item.descendantGitSpawns,
      `runner.files[${index}].descendantGitSpawns`,
    ),
    gitCalls: item.gitCalls,
    descendantGitCalls: item.descendantGitCalls,
  };
  if (result.code !== 0 || result.fail !== 0) {
    return fail(
      "CAPTURE_RUNNER_FAILED",
      `runner file ${file} did not pass`,
    );
  }
  return result;
}

function runnerCapture(
  bytes: Buffer,
  source: string,
): RunnerReportCapture {
  const value = record(json(bytes, source), source);
  if (!Array.isArray(value.files)) {
    return fail("CAPTURE_RUNNER_MISSING_FIELD", "runner.files is required");
  }
  const totals = record(value.totals, "runner.totals");
  for (const key of ["tests", "pass", "fail"]) {
    if (!(key in totals)) {
      return fail(
        "CAPTURE_RUNNER_MISSING_FIELD",
        `runner.totals.${key} is required`,
      );
    }
  }
  const files = value.files.map((item, index) =>
    runnerFile(item, index),
  );
  if (files.length === 0 || integer(totals.tests, "runner.totals.tests") <= 0) {
    return fail("CAPTURE_RUNNER_LOSS", "runner report must contain tests");
  }
  if (
    integer(totals.fail, "runner.totals.fail") !== 0 ||
    integer(totals.pass, "runner.totals.pass") !== integer(
      totals.tests,
      "runner.totals.tests",
    )
  ) {
    return fail("CAPTURE_RUNNER_FAILED", "runner report contains failed tests");
  }
  const names = files.map((item) => item.file);
  if (new Set(names).size !== names.length) {
    return fail("CAPTURE_RUNNER", "runner.files contains duplicate files");
  }
  const parent = files.reduce((sum, item) => sum + item.gitSpawns, 0);
  const descendant = files.reduce(
    (sum, item) => sum + item.descendantGitSpawns,
    0,
  );
  const recorded = files.reduce((sum, item) => sum + item.gitCalls.length, 0);
  if (recorded > parent) {
    return fail(
      "CAPTURE_RUNNER",
      "runner recorded calls exceed emitted gitSpawns",
    );
  }
  if (parent - recorded !== 0) {
    return fail(
      "CAPTURE_RUNNER_UNRECORDED",
      "runner report contains unrecorded git spawns",
    );
  }
  return {
    parent,
    descendant,
    tests: integer(totals.tests, "runner.totals.tests"),
    files: [...names].sort(codeUnitCompare),
    unrecorded: parent - recorded,
  };
}

function sourceAnchors(
  contract: ContractManifestContract,
  root: string,
): void {
  const linesByFile = new Map<string, string[]>();
  for (const step of contract.steps) {
    const source = step.source;
    let lines = linesByFile.get(source.file);
    if (!lines) {
      try {
        lines = readFileSync(
          resolveRepositoryPath(source.file, root),
          "utf8",
        ).split(/\r?\n/u);
      } catch (error) {
        return fail(
          "CAPTURE_ANCHOR",
          `cannot read ${source.file}: ${
            error instanceof Error ? error.message : String(error)
          }`,
        );
      }
      linesByFile.set(source.file, lines);
    }
    if (lines[source.line - 1] === undefined) {
      return fail(
        "CAPTURE_ANCHOR",
        `${source.file}:${source.line} is outside the source file`,
      );
    }
  }
}

function mappingValue(
  value: unknown,
  description: string,
): ReductionMapping {
  const item = record(value, description);
  const removed = identifier(item.removed, `${description}.removed`);
  const survivor = identifier(item.survivor, `${description}.survivor`);
  const keys = Object.keys(item);
  if (keys.some((key) => key !== "removed" && key !== "survivor")) {
    return fail(
      "CAPTURE_INPUT_UNKNOWN_FIELD",
      `${description} has unknown field ${
        keys.find((key) => key !== "removed" && key !== "survivor")
      }`,
    );
  }
  return { removed, survivor };
}

function stableValue(value: unknown): unknown {
  if (Array.isArray(value)) {
    return value.map((item) => stableValue(item));
  }
  if (value !== null && typeof value === "object") {
    const object = value as Record<string, unknown>;
    return Object.fromEntries(
      Object.keys(object)
        .sort(codeUnitCompare)
        .map((key) => [key, stableValue(object[key])]),
    );
  }
  return value;
}

function codeUnitCompare(left: string, right: string): number {
  return left < right ? -1 : left > right ? 1 : 0;
}

function canonicalJson(value: unknown): string {
  return JSON.stringify(stableValue(value));
}

function negateCount(value: number): number {
  return value === 0 ? 0 : -value;
}

interface LedgerTransition {
  expected: number;
  delta: number;
  post: number;
}

interface LedgerSnapshot {
  spawns: LedgerTransition;
  tests: LedgerTransition;
  files: LedgerTransition;
}

function ledgerSnapshot(
  root: string,
  repositoryPath: string,
  removedSourceFile: string,
  prefixLength: number,
): LedgerSnapshot {
  const input = inputBytes(repositoryPath, root, "ledger path");
  const ledger = record(json(input.bytes, repositoryPath), "ledger");
  const files = record(ledger.files, "ledger.files");
  let tests = 0;
  const sum = Object.values(files).reduce<number>((total, value, index) => {
    const entry = record(value, `ledger.files[${index}]`);
    tests += integer(entry.tests, `ledger.files[${index}].tests`);
    return total + integer(entry.spawns, `ledger.files[${index}].spawns`);
  }, 0);
  const laneSpawns = integer(ledger.laneSpawns, "ledger.laneSpawns");
  if (laneSpawns !== sum) {
    return fail(
      "CAPTURE_INPUT",
      `ledger.laneSpawns ${laneSpawns} does not equal entry sum ${sum}`,
    );
  }
  const removed = record(
    files[removedSourceFile],
    `ledger.files.${removedSourceFile}`,
  );
  const removedSpawns = integer(
    removed.spawns,
    `ledger.files.${removedSourceFile}.spawns`,
  );
  if (removedSpawns !== prefixLength) {
    return fail(
      "CAPTURE_INPUT",
      "removed contract ledger cost must equal the complete removed prefix",
    );
  }
  const removedTests = integer(
    removed.tests,
    `ledger.files.${removedSourceFile}.tests`,
  );
  const fileCount = Object.keys(files).length;
  return {
    spawns: {
      expected: laneSpawns,
      delta: negateCount(removedSpawns),
      post: laneSpawns - removedSpawns,
    },
    tests: {
      expected: tests,
      delta: negateCount(removedTests),
      post: tests - removedTests,
    },
    files: {
      expected: fileCount,
      delta: -1,
      post: fileCount - 1,
    },
  };
}

function perfLaneCeiling(root: string, repositoryPath: string): number {
  const input = inputBytes(repositoryPath, root, "performance budget path");
  const budget = record(json(input.bytes, repositoryPath), "performance budget");
  const contracts = record(budget.contracts, "performance budget.contracts");
  const baseline = integer(
    contracts.laneSpawnBaseline,
    "performance budget.contracts.laneSpawnBaseline",
  );
  if (!Array.isArray(contracts.ceilingRaises)) {
    return fail(
      "CAPTURE_INPUT",
      "performance budget.contracts.ceilingRaises must be an array",
    );
  }
  return contracts.ceilingRaises.reduce((total, value, index) => {
    const raise = record(
      value,
      `performance budget.contracts.ceilingRaises[${index}]`,
    );
    return total + integer(
      raise.spawns,
      `performance budget.contracts.ceilingRaises[${index}].spawns`,
    );
  }, baseline);
}

function claimFor(
  options: CaptureContractReductionOptions,
  output: { relative: string },
  contract: ContractManifestContract,
  survivor: ContractManifestContract,
  removedBaseline: NormalizedPilotReport,
  manifestIds: readonly string[],
  ledger: LedgerSnapshot,
  perfExpected: number,
): ExactPrefixClaim {
  const stepMappings = options.stepMappings
    ? options.stepMappings.map((item, index) =>
      mappingValue(item, `proof.stepMappings[${index}]`),
    )
    : contract.steps.map((step) => ({ removed: step.id, survivor: step.id }));
  const exactMappings = (options.exactMappings ?? []).map((item, index) =>
    mappingValue(item, `proof.exactMappings[${index}]`),
  );
  const aliasMappings = options.aliasMappings ?? [];
  const aliases = aliasMappings.map((item, index) => {
    const mapping = mappingValue(
      { removed: item.removed, survivor: item.survivor },
      `proof.aliasMappings[${index}]`,
    );
    if (item.reviewed !== ALIAS_REVIEW || typeof item.rationale !== "string") {
      return fail(
        "CAPTURE_INPUT",
        `proof.aliasMappings[${index}] must be human-reviewed with rationale`,
      );
    }
    return {
      ...mapping,
      field: item.field,
      rationale: item.rationale,
      reviewed: ALIAS_REVIEW,
    };
  });
  const mappedSurvivors = new Set(stepMappings.map((item) => item.survivor));
  const survivorExtras = survivor.steps
    .map((step) => step.id)
    .filter((id) => !mappedSurvivors.has(id));
  const afterIds = manifestIds.filter((id) => id !== contract.id);
  const ledgerPath = options.ledgerPath ?? "test/contracts/ledger.json";
  const perfPath = options.perfPath ?? "test/perf-budgets.json";
  const ledgerDelta = options.ledgerDelta ?? ledger.spawns.delta;
  if (ledgerDelta !== ledger.spawns.delta) {
    return fail(
      "CAPTURE_INPUT",
      "ledger delta must equal the removed ledger entry spawn cost",
    );
  }
  const perfDelta = options.perfDelta
    ?? negateCount(removedBaseline.gitCalls.length);
  return {
    type: REDUCTION_PROOF_TYPE,
    lifecycleId: identifier(options.lifecycleId, "lifecycle id"),
    capture: {
      path: output.relative,
      sha256: "0".repeat(64),
    },
    removedContractId: identifier(
      options.removedContractId,
      "removed contract id",
    ),
    survivorContractId: identifier(
      options.survivorContractId,
      "survivor contract id",
    ),
    removedPrefix: {
      sourceStart: 0,
      targetStart: 0,
      length: removedBaseline.gitCalls.length,
      records: removedBaseline.gitCalls,
    },
    stepMappings,
    exactMappings,
    aliasMappings: aliases,
    survivorExtras,
    afterIds,
    ledger: {
      path: ledgerPath,
      expected: ledger.spawns.expected,
      delta: ledger.spawns.delta,
      post: ledger.spawns.post,
      tests: ledger.tests,
      files: ledger.files,
    },
    perf: {
      path: perfPath,
      expected: perfExpected,
      delta: perfDelta,
      post: perfExpected + perfDelta,
    },
    predecessors: options.predecessors ?? [],
    supersedes: options.supersedes ?? [],
  };
}

export function captureContractReduction(
  options: CaptureContractReductionOptions,
): ContractReductionCapture {
  const root = getRepositoryRoot();
  const output = outputPath(options.output, root);
  if (options.force !== undefined && typeof options.force !== "boolean") {
    return fail("CAPTURE_INPUT", "force must be boolean");
  }
  if (!options.force && existsSync(output.absolute)) {
    return fail(
      "CAPTURE_OUTPUT_EXISTS",
      `capture output already exists: ${output.relative}; pass --force to overwrite`,
    );
  }

  const manifestInput = inputBytes(options.manifest, root, "manifest path");
  const removedInput = inputBytes(
    options.removedBaseline,
    root,
    "removed baseline path",
  );
  const survivorInput = inputBytes(
    options.survivorBaseline,
    root,
    "survivor baseline path",
  );
  const runnerInput = inputBytes(
    options.runnerReport,
    root,
    "runner report path",
  );
  let manifest: ContractManifest;
  try {
    manifest = validateContractManifest(
      json(manifestInput.bytes, options.manifest) as ContractManifest,
    );
  } catch (error) {
    return fail(
      "CAPTURE_INPUT",
      `manifest is invalid: ${error instanceof Error ? error.message : String(error)}`,
    );
  }
  const removedContractId = identifier(
    options.removedContractId,
    "removed contract id",
  );
  const survivorContractId = identifier(
    options.survivorContractId,
    "survivor contract id",
  );
  const contract = manifest.contracts.find(
    (item) => item.id === removedContractId,
  );
  const survivor = manifest.contracts.find(
    (item) => item.id === survivorContractId,
  );
  if (!contract) {
    return fail("CAPTURE_INPUT", `manifest has no contract ${removedContractId}`);
  }
  if (!survivor) {
    return fail("CAPTURE_INPUT", `manifest has no contract ${survivorContractId}`);
  }
  sourceAnchors(contract, root);
  const removed = baseline(removedInput.bytes, options.removedBaseline);
  const retained = baseline(
    survivorInput.bytes,
    options.survivorBaseline,
  );
  const runner = runnerCapture(runnerInput.bytes, options.runnerReport);
  const ledgerPath = options.ledgerPath ?? "test/contracts/ledger.json";
  const perfPath = options.perfPath ?? "test/perf-budgets.json";
  const claim = claimFor(
    options,
    output,
    contract,
    survivor,
    removed,
    manifest.contracts.map((item) => item.id),
    ledgerSnapshot(
      root,
      ledgerPath,
      contract.source.file,
      removed.gitCalls.length,
    ),
    perfLaneCeiling(root, perfPath),
  );
  if (claim.removedContractId !== contract.id) {
    return fail(
      "CAPTURE_INPUT",
      "proof.removedContractId must bind to the selected manifest contract",
    );
  }
  if (claim.survivorContractId !== survivor.id) {
    return fail(
      "CAPTURE_INPUT",
      "proof.survivorContractId must bind to the survivor manifest contract",
    );
  }
  const removedStepIds = new Set(contract.steps.map((step) => step.id));
  const survivorStepIds = new Set(survivor.steps.map((step) => step.id));
  if (claim.stepMappings.length !== contract.steps.length) {
    return fail(
      "CAPTURE_INPUT",
      "proof.stepMappings must be total over the removed contract steps",
    );
  }
  const mappedSurvivors = new Set<string>();
  for (const mapping of claim.stepMappings) {
    if (!removedStepIds.has(mapping.removed)) {
      return fail(
        "CAPTURE_INPUT",
        `step mapping refers to missing removed step ${mapping.removed}`,
      );
    }
    if (!survivorStepIds.has(mapping.survivor)) {
      return fail(
        "CAPTURE_INPUT",
        `step mapping refers to missing survivor step ${mapping.survivor}`,
      );
    }
    mappedSurvivors.add(mapping.survivor);
  }
  for (let index = 0; index < contract.steps.length; index += 1) {
    if (claim.stepMappings[index].removed !== contract.steps[index].id) {
      return fail(
        "CAPTURE_INPUT",
        "proof.stepMappings must cover removed contract steps in order",
      );
    }
  }
  const expectedExtras = survivor.steps
    .map((step) => step.id)
    .filter((id) => !mappedSurvivors.has(id));
  if (
    claim.survivorExtras.length !== expectedExtras.length ||
    claim.survivorExtras.some((id, index) => id !== expectedExtras[index])
  ) {
    return fail(
      "CAPTURE_INPUT",
      "proof.survivorExtras must equal the unmapped survivor steps",
    );
  }

  const certificate = {
    schemaVersion: 1 as const,
    generatedAt: new Date().toISOString(),
    proof: claim,
    inputs: {
      manifest: manifestInput.input,
      removedBaseline: removedInput.input,
      survivorBaseline: survivorInput.input,
      runnerReport: runnerInput.input,
    },
    contract,
    baselines: { removed, survivor: retained },
    runner,
  } satisfies ContractReductionCapture;
  certificate.proof.capture.sha256 = hashContractReduction(certificate);
  const validated = validateContractReduction(certificate);
  mkdirSync(path.dirname(output.absolute), { recursive: true });
  try {
    writeFileSync(
      output.absolute,
      `${canonicalJson(validated)}\n`,
      options.force ? { encoding: "utf8", flag: "w" } : {
        encoding: "utf8",
        flag: "wx",
      },
    );
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code === "EEXIST" && !options.force) {
      return fail(
        "CAPTURE_OUTPUT_EXISTS",
        `capture output already exists: ${output.relative}; pass --force to overwrite`,
      );
    }
    return fail(
      "CAPTURE_OUTPUT",
      `cannot write ${output.relative}: ${
        error instanceof Error ? error.message : String(error)
      }`,
    );
  }
  return validated;
}

function parseArguments(
  argv: readonly string[],
): CaptureContractReductionOptions {
  type StringOptionKey =
    | "manifest"
    | "removedBaseline"
    | "survivorBaseline"
    | "runnerReport"
    | "output"
    | "lifecycleId"
    | "removedContractId"
    | "survivorContractId"
    | "mappingFile"
    | "ledgerPath"
    | "perfPath";
  const flags = new Map<string, StringOptionKey>([
    ["--manifest", "manifest"],
    ["--removed-baseline", "removedBaseline"],
    ["--survivor-baseline", "survivorBaseline"],
    ["--runner-report", "runnerReport"],
    ["--output", "output"],
    ["--lifecycle-id", "lifecycleId"],
    ["--removed-contract-id", "removedContractId"],
    ["--survivor-contract-id", "survivorContractId"],
    ["--mapping-file", "mappingFile"],
    ["--ledger-path", "ledgerPath"],
    ["--perf-path", "perfPath"],
  ]);
  const values: Partial<CaptureContractReductionOptions> = {};
  const explicit = new Set<StringOptionKey>();
  let force = false;
  for (let index = 0; index < argv.length; index += 1) {
    const flag = argv[index];
    if (flag === "--force") {
      if (force) {
        return fail("CAPTURE_INPUT_UNKNOWN_ARGUMENT", "duplicate argument --force");
      }
      force = true;
      continue;
    }
    const key = flags.get(flag);
    if (!key) {
      return fail(
        "CAPTURE_INPUT_UNKNOWN_ARGUMENT",
        `unknown argument ${flag}; authored hashes, counts, and snapshots are not accepted`,
      );
    }
    if (explicit.has(key)) {
      return fail("CAPTURE_INPUT", `duplicate argument ${flag}`);
    }
    explicit.add(key);
    const value = argv[index + 1];
    if (!value || value.startsWith("--")) {
      return fail("CAPTURE_INPUT", `${flag} requires one value`);
    }
    values[key] = value;
    index += 1;
  }
  for (const key of [
    "manifest",
    "removedBaseline",
    "survivorBaseline",
    "runnerReport",
    "output",
  ] as const) {
    if (!values[key]) {
      return fail("CAPTURE_INPUT", `missing required argument --${key}`);
    }
  }
  if (values.mappingFile) {
    const mappingInput = inputBytes(
      values.mappingFile,
      getRepositoryRoot(),
      "mapping file path",
    );
    let mapping: MappingFile;
    try {
      mapping = validateMappingFile(json(mappingInput.bytes, values.mappingFile));
    } catch (error) {
      return fail(
        "CAPTURE_INPUT",
        `mapping file is invalid: ${
          error instanceof Error ? error.message : String(error)
        }`,
      );
    }
    for (const key of [
      "lifecycleId",
      "removedContractId",
      "survivorContractId",
    ] as const) {
      if (explicit.has(key) && values[key] !== mapping[key]) {
        return fail(
          "CAPTURE_MAPPING_CONFLICT",
          `${key} conflicts with mapping file`,
        );
      }
    }
    return {
      ...values,
      ...mapping,
      force,
    } as CaptureContractReductionOptions;
  }
  for (const key of [
    "lifecycleId",
    "removedContractId",
    "survivorContractId",
  ] as const) {
    if (!values[key]) {
      return fail("CAPTURE_INPUT", `missing required argument --${key}`);
    }
  }
  return { ...values, force } as CaptureContractReductionOptions;
}

export function runCaptureContractReductionCli(
  argv: readonly string[],
): number {
  try {
    captureContractReduction(parseArguments(argv));
    return 0;
  } catch (error) {
    process.stderr.write(`${error instanceof Error ? error.message : String(error)}\n`);
    return 1;
  }
}

if (
  process.argv[1] &&
  import.meta.url === pathToFileURL(path.resolve(process.argv[1])).href
) {
  process.exitCode = runCaptureContractReductionCli(process.argv.slice(2));
}
