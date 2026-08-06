import type { NormalizedPilotReport } from "../../../scripts/verify-contract-pilot-parity.js";
import {
  validateContractManifest,
  type ContractManifestContract,
} from "./manifest.js";
import { assertSafeRepoRelativePath } from "../../support/repoRoot.js";

export const REDUCTION_PROOF_TYPE = "exact-prefix/v1" as const;
export const ALIAS_REVIEW = "human-reviewed" as const;

export type ReductionMapping = {
  removed: string;
  survivor: string;
};

export type ReviewedAliasMapping = ReductionMapping & {
  rationale: string;
  reviewed: typeof ALIAS_REVIEW;
};

export interface CaptureInput {
  path: string;
  sha256: string;
  bytes: number;
  raw: string;
}

export interface RunnerReportCapture {
  parent: number;
  descendant: number;
  tests: string[];
  files: string[];
  unrecorded: number;
}

export interface ExactPrefixClaim {
  type: typeof REDUCTION_PROOF_TYPE;
  lifecycleId: string;
  capture: {
    path: string;
    sha256: string;
  };
  removedContractId: string;
  survivorContractId: string;
  removedPrefix: {
    startsAt: 0;
    records: string[];
  };
  stepMappings: ReductionMapping[];
  exactMappings: ReductionMapping[];
  aliasMappings: ReviewedAliasMapping[];
  afterIds: string[];
  ledger: {
    path: string;
    expected: number;
  };
  perf: {
    path: string;
    expected: number;
  };
  predecessors: string[];
  supersedes: string[];
}

export interface ContractReductionCapture {
  schemaVersion: 1;
  generatedAt: string;
  proof: ExactPrefixClaim;
  inputs: {
    manifest: CaptureInput;
    removedBaseline: CaptureInput;
    survivorBaseline: CaptureInput;
    runnerReport: CaptureInput;
  };
  contract: ContractManifestContract;
  baselines: {
    removed: NormalizedPilotReport;
    survivor: NormalizedPilotReport;
  };
  runner: RunnerReportCapture;
}

export class ReductionValidationError extends Error {
  readonly code: string;

  constructor(code: string, message: string) {
    super(`${code}: ${message}`);
    this.name = "ReductionValidationError";
    this.code = code;
  }
}

function fail(code: string, message: string): never {
  throw new ReductionValidationError(code, message);
}

function record(value: unknown, description: string): Record<string, unknown> {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    return fail("REDUCTION_INPUT", `${description} must be an object`);
  }
  return value as Record<string, unknown>;
}

function exactKeys(
  value: Record<string, unknown>,
  allowedKeys: readonly string[],
  description: string,
): void {
  const allowed = new Set(allowedKeys);
  for (const key of Object.keys(value)) {
    if (!allowed.has(key)) {
      fail(
        "REDUCTION_INPUT_UNKNOWN_FIELD",
        `${description} has unknown field ${key}`,
      );
    }
  }
}

function text(value: unknown, description: string): string {
  if (typeof value !== "string" || value.length === 0) {
    return fail("REDUCTION_INPUT", `${description} must be a non-empty string`);
  }
  return value;
}

function identifier(value: unknown, description: string): string {
  const result = text(value, description);
  if (!/^[A-Za-z0-9][A-Za-z0-9._:-]*$/.test(result)) {
    return fail("REDUCTION_INPUT", `${description} must be a stable identifier`);
  }
  return result;
}

function nonNegativeInteger(value: unknown, description: string): number {
  if (
    typeof value !== "number" ||
    !Number.isSafeInteger(value) ||
    value < 0
  ) {
    return fail(
      "REDUCTION_INPUT",
      `${description} must be a finite non-negative safe integer`,
    );
  }
  return value;
}

function safePath(value: unknown, description: string): string {
  try {
    return assertSafeRepoRelativePath(value, description);
  } catch (error) {
    return fail(
      "REDUCTION_PATH",
      error instanceof Error ? error.message : String(error),
    );
  }
}

function sha256(value: unknown, description: string): string {
  const result = text(value, description);
  if (!/^[0-9a-f]{64}$/.test(result)) {
    return fail("REDUCTION_INPUT", `${description} must be lowercase SHA-256`);
  }
  return result;
}

function uniqueIdentifiers(
  value: unknown,
  description: string,
): string[] {
  if (!Array.isArray(value)) {
    return fail("REDUCTION_INPUT", `${description} must be an array`);
  }
  const result = value.map((item, index) =>
    identifier(item, `${description}[${index}]`),
  );
  if (new Set(result).size !== result.length) {
    return fail("REDUCTION_INPUT", `${description} must not contain duplicate ids`);
  }
  return result;
}

function mapping(
  value: unknown,
  description: string,
): ReductionMapping {
  const item = record(value, description);
  exactKeys(item, ["removed", "survivor"], description);
  return {
    removed: identifier(item.removed, `${description}.removed`),
    survivor: identifier(item.survivor, `${description}.survivor`),
  };
}

function aliases(
  value: unknown,
  description: string,
): ReviewedAliasMapping[] {
  if (!Array.isArray(value)) {
    return fail("REDUCTION_INPUT", `${description} must be an array`);
  }
  return value.map((entry, index) => {
    const item = record(entry, `${description}[${index}]`);
    exactKeys(
      item,
      ["removed", "survivor", "rationale", "reviewed"],
      `${description}[${index}]`,
    );
    if (item.reviewed !== ALIAS_REVIEW) {
      return fail(
        "REDUCTION_INPUT",
        `${description}[${index}] must be documented as human-reviewed`,
      );
    }
    return {
      removed: identifier(item.removed, `${description}[${index}].removed`),
      survivor: identifier(item.survivor, `${description}[${index}].survivor`),
      rationale: text(
        item.rationale,
        `${description}[${index}].rationale`,
      ),
      reviewed: ALIAS_REVIEW,
    };
  });
}

function validateClaim(value: unknown): ExactPrefixClaim {
  const claim = record(value, "proof");
  exactKeys(
    claim,
    [
      "type",
      "lifecycleId",
      "capture",
      "removedContractId",
      "survivorContractId",
      "removedPrefix",
      "stepMappings",
      "exactMappings",
      "aliasMappings",
      "afterIds",
      "ledger",
      "perf",
      "predecessors",
      "supersedes",
    ],
    "proof",
  );
  if (claim.type !== REDUCTION_PROOF_TYPE) {
    return fail(
      "REDUCTION_INPUT",
      `proof.type must be ${REDUCTION_PROOF_TYPE}`,
    );
  }
  const lifecycleId = identifier(claim.lifecycleId, "proof.lifecycleId");
  const removedContractId = identifier(
    claim.removedContractId,
    "proof.removedContractId",
  );
  const survivorContractId = identifier(
    claim.survivorContractId,
    "proof.survivorContractId",
  );
  if (removedContractId === survivorContractId) {
    return fail(
      "REDUCTION_INPUT",
      "proof removedContractId and survivorContractId must differ",
    );
  }
  const capture = record(claim.capture, "proof.capture");
  exactKeys(capture, ["path", "sha256"], "proof.capture");
  const capturePath = safePath(capture.path, "proof.capture.path");
  const captureHash = sha256(capture.sha256, "proof.capture.sha256");

  const prefix = record(claim.removedPrefix, "proof.removedPrefix");
  exactKeys(prefix, ["startsAt", "records"], "proof.removedPrefix");
  if (prefix.startsAt !== 0) {
    return fail(
      "REDUCTION_INPUT",
      "exact-prefix/v1 proof must start at zero",
    );
  }
  const records = uniqueIdentifiers(prefix.records, "proof.removedPrefix.records");

  const stepMappingsValue = claim.stepMappings;
  if (!Array.isArray(stepMappingsValue)) {
    return fail("REDUCTION_INPUT", "proof.stepMappings must be an array");
  }
  const stepMappings = stepMappingsValue.map((item, index) =>
    mapping(item, `proof.stepMappings[${index}]`),
  );
  if (stepMappings.length !== records.length) {
    return fail(
      "REDUCTION_INPUT",
      "proof.stepMappings must be total over the removed prefix",
    );
  }
  const mappedRemoved = new Set<string>();
  const mappedSurvivors = new Set<string>();
  for (let index = 0; index < stepMappings.length; index += 1) {
    const current = stepMappings[index];
    if (current.removed !== records[index]) {
      return fail(
        "REDUCTION_INPUT",
        "proof.stepMappings must preserve removed-prefix order",
      );
    }
    if (mappedRemoved.has(current.removed)) {
      return fail(
        "REDUCTION_INPUT",
        "proof.stepMappings must be total and non-duplicated",
      );
    }
    if (mappedSurvivors.has(current.survivor)) {
      return fail(
        "REDUCTION_INPUT",
        "proof.stepMappings must be injective over survivor steps",
      );
    }
    mappedRemoved.add(current.removed);
    mappedSurvivors.add(current.survivor);
  }

  if (!Array.isArray(claim.exactMappings)) {
    return fail("REDUCTION_INPUT", "proof.exactMappings must be an array");
  }
  const exactMappings = claim.exactMappings.map((item, index) =>
    mapping(item, `proof.exactMappings[${index}]`),
  );
  const aliasMappings = aliases(claim.aliasMappings, "proof.aliasMappings");
  const afterIds = uniqueIdentifiers(claim.afterIds, "proof.afterIds");
  if (afterIds.length === 0) {
    return fail("REDUCTION_INPUT", "proof.afterIds must not be empty");
  }
  if (!afterIds.includes(survivorContractId)) {
    return fail(
      "REDUCTION_INPUT",
      "proof.afterIds must include survivorContractId",
    );
  }

  const reference = (value: unknown, description: string) => {
    const item = record(value, description);
    exactKeys(item, ["path", "expected"], description);
    return {
      path: safePath(item.path, `${description}.path`),
      expected: nonNegativeInteger(item.expected, `${description}.expected`),
    };
  };
  const ledger = reference(claim.ledger, "proof.ledger");
  const perf = reference(claim.perf, "proof.perf");
  return {
    type: REDUCTION_PROOF_TYPE,
    lifecycleId,
    capture: { path: capturePath, sha256: captureHash },
    removedContractId,
    survivorContractId,
    removedPrefix: { startsAt: 0, records },
    stepMappings,
    exactMappings,
    aliasMappings,
    afterIds,
    ledger,
    perf,
    predecessors: uniqueIdentifiers(claim.predecessors, "proof.predecessors"),
    supersedes: uniqueIdentifiers(claim.supersedes, "proof.supersedes"),
  };
}

function validateInput(value: unknown, description: string): CaptureInput {
  const item = record(value, description);
  exactKeys(item, ["path", "sha256", "bytes", "raw"], description);
  return {
    path: safePath(item.path, `${description}.path`),
    sha256: sha256(item.sha256, `${description}.sha256`),
    bytes: nonNegativeInteger(item.bytes, `${description}.bytes`),
    raw: typeof item.raw === "string"
      ? item.raw
      : fail("REDUCTION_INPUT", `${description}.raw must be text`),
  };
}

function validateReport(
  value: unknown,
  description: string,
): NormalizedPilotReport {
  const report = record(value, description);
  exactKeys(report, ["testCounts", "spawnCounts", "gitCalls"], description);
  const counts = record(report.testCounts, `${description}.testCounts`);
  exactKeys(counts, ["total", "passed", "failed", "skipped"], `${description}.testCounts`);
  const spawns = record(report.spawnCounts, `${description}.spawnCounts`);
  exactKeys(spawns, ["parent", "descendant"], `${description}.spawnCounts`);
  const gitCalls = report.gitCalls;
  if (!Array.isArray(gitCalls)) {
    return fail("REDUCTION_INPUT", `${description}.gitCalls must be an array`);
  }
  const result = report as unknown as NormalizedPilotReport;
  for (const key of ["total", "passed", "failed", "skipped"] as const) {
    nonNegativeInteger(counts[key], `${description}.testCounts.${key}`);
  }
  for (const key of ["parent", "descendant"] as const) {
    nonNegativeInteger(spawns[key], `${description}.spawnCounts.${key}`);
  }
  if (
    result.testCounts.failed !== 0 ||
    result.testCounts.skipped !== 0 ||
    result.testCounts.passed !== result.testCounts.total ||
    result.testCounts.total === 0
  ) {
    return fail(
      "REDUCTION_BASELINE",
      `${description} must be a non-empty zero-loss report`,
    );
  }
  return result;
}

function validateRunner(value: unknown): RunnerReportCapture {
  const runner = record(value, "runner");
  exactKeys(runner, ["parent", "descendant", "tests", "files", "unrecorded"], "runner");
  const tests = Array.isArray(runner.tests)
    ? runner.tests.map((item, index) =>
      safePath(item, `runner.tests[${index}]`),
    )
    : fail("REDUCTION_INPUT", "runner.tests must be an array");
  if (new Set(tests).size !== tests.length) {
    return fail("REDUCTION_INPUT", "runner.tests must not contain duplicate paths");
  }
  return {
    parent: nonNegativeInteger(runner.parent, "runner.parent"),
    descendant: nonNegativeInteger(runner.descendant, "runner.descendant"),
    tests,
    files: runner.files instanceof Array
      ? runner.files.map((item, index) => safePath(item, `runner.files[${index}]`))
      : fail("REDUCTION_INPUT", "runner.files must be an array"),
    unrecorded: nonNegativeInteger(runner.unrecorded, "runner.unrecorded"),
  };
}

function validateCertificate(value: unknown): ContractReductionCapture {
  const certificate = record(value, "reduction capture");
  exactKeys(
    certificate,
    [
      "schemaVersion",
      "generatedAt",
      "proof",
      "inputs",
      "contract",
      "baselines",
      "runner",
    ],
    "reduction capture",
  );
  if (certificate.schemaVersion !== 1) {
    return fail("REDUCTION_INPUT", "reduction capture schemaVersion must be 1");
  }
  const inputs = record(certificate.inputs, "inputs");
  exactKeys(
    inputs,
    ["manifest", "removedBaseline", "survivorBaseline", "runnerReport"],
    "inputs",
  );
  const baselines = record(certificate.baselines, "baselines");
  exactKeys(baselines, ["removed", "survivor"], "baselines");
  let validatedContract: ContractManifestContract;
  try {
    validatedContract = validateContractManifest({
      schemaVersion: 1,
      contracts: [certificate.contract as ContractManifestContract],
    }).contracts[0];
  } catch (error) {
    return fail(
      "REDUCTION_INPUT",
      `contract must be the existing manifest contract: ${
        error instanceof Error ? error.message : String(error)
      }`,
    );
  }
  const result: ContractReductionCapture = {
    schemaVersion: 1,
    generatedAt: text(certificate.generatedAt, "generatedAt"),
    proof: validateClaim(certificate.proof),
    inputs: {
      manifest: validateInput(inputs.manifest, "inputs.manifest"),
      removedBaseline: validateInput(
        inputs.removedBaseline,
        "inputs.removedBaseline",
      ),
      survivorBaseline: validateInput(
        inputs.survivorBaseline,
        "inputs.survivorBaseline",
      ),
      runnerReport: validateInput(inputs.runnerReport, "inputs.runnerReport"),
    },
    contract: validatedContract,
    baselines: {
      removed: validateReport(baselines.removed, "baselines.removed"),
      survivor: validateReport(baselines.survivor, "baselines.survivor"),
    },
    runner: validateRunner(certificate.runner),
  };
  if (Number.isNaN(Date.parse(result.generatedAt))) {
    return fail("REDUCTION_INPUT", "generatedAt must be an ISO timestamp");
  }
  if (result.proof.removedContractId !== result.contract.id) {
    return fail(
      "REDUCTION_INPUT",
      "proof.removedContractId must bind to contract.id",
    );
  }
  return result;
}

export function validateContractReduction(
  value: unknown,
): ContractReductionCapture {
  return validateCertificate(value);
}

export function validateExactPrefixProof(value: unknown): ExactPrefixClaim {
  return validateClaim(value);
}
