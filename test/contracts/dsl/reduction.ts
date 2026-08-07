import { createHash } from "node:crypto";
import type { NormalizedPilotReport } from "../../../scripts/verify-contract-pilot-parity.js";
import {
  validateContractManifest,
  type ContractManifest,
  type ContractManifestContract,
} from "./manifest.js";
import { assertSafeRepoRelativePath } from "../../support/repoRoot.js";

export const REDUCTION_PROOF_TYPE = "exact-prefix/v1" as const;
export const ALIAS_REVIEW = "human-reviewed" as const;

/**
 * These are the only manifest-step properties whose values can be declared as
 * aliases.  Ids are mapped by stepMappings and are deliberately not aliases.
 */
export const REDUCTION_ALIAS_FIELDS = [
  "category",
  "source",
  "fixtureId",
  "parameters",
  "facets",
  "dependsOn",
  "obligations",
] as const;

export type ReductionAliasField = typeof REDUCTION_ALIAS_FIELDS[number];

export type ReductionMapping = {
  removed: string;
  survivor: string;
};

export type ReviewedAliasMapping = ReductionMapping & {
  field: ReductionAliasField;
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
  tests: number;
  files: string[];
  unrecorded: number;
}

export type NormalizedGitCall = NormalizedPilotReport["gitCalls"][number];

export interface CountTransition {
  expected: number;
  delta: number;
  post: number;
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
    sourceStart: 0;
    targetStart: 0;
    length: number;
    records: NormalizedPilotReport["gitCalls"];
  };
  stepMappings: ReductionMapping[];
  exactMappings: ReductionMapping[];
  aliasMappings: ReviewedAliasMapping[];
  survivorExtras: string[];
  afterIds: string[];
  ledger: CountTransition & {
    path: string;
    tests: CountTransition;
    files: CountTransition;
  };
  perf: CountTransition & {
    path: string;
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

function codeUnitCompare(left: string, right: string): number {
  return left < right ? -1 : left > right ? 1 : 0;
}

function stableJsonValue(value: unknown): unknown {
  if (Array.isArray(value)) {
    return value.map((item) => stableJsonValue(item));
  }
  if (value !== null && typeof value === "object") {
    const object = value as Record<string, unknown>;
    return Object.fromEntries(
      Object.keys(object)
        .sort(codeUnitCompare)
        .map((key) => [key, stableJsonValue(object[key])]),
    );
  }
  return value;
}

/** The sole hash recipe for a reduction certificate. */
export function hashContractReduction(
  certificate: ContractReductionCapture,
): string {
  const unsigned = {
    schemaVersion: certificate.schemaVersion,
    proof: {
      ...certificate.proof,
      capture: {
        ...certificate.proof.capture,
        sha256: "0".repeat(64),
      },
    },
    inputs: certificate.inputs,
    contract: certificate.contract,
    baselines: certificate.baselines,
    runner: certificate.runner,
  };
  return createHash("sha256")
    .update(JSON.stringify(stableJsonValue(unsigned)))
    .digest("hex");
}

/**
 * Mapping files contain only proof choices.  Source artifacts and the output
 * path remain explicit capture inputs and cannot be smuggled through this
 * object.
 */
export const MAPPING_FILE_KEYS = [
  "lifecycleId",
  "removedContractId",
  "survivorContractId",
  "stepMappings",
  "exactMappings",
  "aliasMappings",
  "ledgerPath",
  "ledgerDelta",
  "perfPath",
  "perfDelta",
  "predecessors",
  "supersedes",
] as const;

export type MappingFile = {
  lifecycleId: string;
  removedContractId: string;
  survivorContractId: string;
  stepMappings: ReductionMapping[];
  exactMappings: ReductionMapping[];
  aliasMappings: ReviewedAliasMapping[];
  ledgerPath: string;
  ledgerDelta: number;
  perfPath: string;
  perfDelta: number;
  predecessors: string[];
  supersedes: string[];
};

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

function requiredKeys(
  value: Record<string, unknown>,
  keys: readonly string[],
  description: string,
): void {
  for (const key of keys) {
    if (!(key in value)) {
      fail("REDUCTION_INPUT_MISSING_FIELD", `${description}.${key} is required`);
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

function signedInteger(value: unknown, description: string): number {
  if (typeof value !== "number" || !Number.isSafeInteger(value)) {
    return fail("REDUCTION_INPUT", `${description} must be a safe integer`);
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

function uniqueIdentifiers(value: unknown, description: string): string[] {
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

function mapping(value: unknown, description: string): ReductionMapping {
  const item = record(value, description);
  exactKeys(item, ["removed", "survivor"], description);
  requiredKeys(item, ["removed", "survivor"], description);
  return {
    removed: identifier(item.removed, `${description}.removed`),
    survivor: identifier(item.survivor, `${description}.survivor`),
  };
}

function mappings(value: unknown, description: string): ReductionMapping[] {
  if (!Array.isArray(value)) {
    return fail("REDUCTION_INPUT", `${description} must be an array`);
  }
  return value.map((item, index) => mapping(item, `${description}[${index}]`));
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
      ["removed", "survivor", "field", "rationale", "reviewed"],
      `${description}[${index}]`,
    );
    requiredKeys(
      item,
      ["removed", "survivor", "field", "rationale", "reviewed"],
      `${description}[${index}]`,
    );
    const field = item.field;
    if (
      typeof field !== "string" ||
      !REDUCTION_ALIAS_FIELDS.includes(field as ReductionAliasField)
    ) {
      return fail(
        "REDUCTION_INPUT",
        `${description}[${index}].field must be a declared semantic field`,
      );
    }
    if (item.reviewed !== ALIAS_REVIEW) {
      return fail(
        "REDUCTION_INPUT",
        `${description}[${index}] must be documented as human-reviewed`,
      );
    }
    return {
      removed: identifier(item.removed, `${description}[${index}].removed`),
      survivor: identifier(item.survivor, `${description}[${index}].survivor`),
      field: field as ReductionAliasField,
      rationale: text(
        item.rationale,
        `${description}[${index}].rationale`,
      ),
      reviewed: ALIAS_REVIEW,
    };
  });
}

function validateGitCall(value: unknown, description: string): NormalizedGitCall {
  const item = record(value, description);
  const keys = [
    "order",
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
  exactKeys(item, keys, description);
  requiredKeys(item, keys, description);
  if (!Array.isArray(item.argv)) {
    return fail("REDUCTION_INPUT", `${description}.argv must be an array`);
  }
  const argv = item.argv.map((argument, index) =>
    typeof argument === "string"
      ? argument
      : fail("REDUCTION_INPUT", `${description}.argv[${index}] must be text`),
  );
  return {
    order: nonNegativeInteger(item.order, `${description}.order`),
    argv,
    stateId: item.stateId,
    outputId: item.outputId,
    key: item.key,
    status: item.status,
    stdoutBytes: item.stdoutBytes,
    stderrBytes: item.stderrBytes,
    origin: item.origin,
    builder: item.builder,
  };
}

function validateGitCalls(
  value: unknown,
  description: string,
): NormalizedPilotReport["gitCalls"] {
  if (!Array.isArray(value)) {
    return fail("REDUCTION_INPUT", `${description} must be an array`);
  }
  const result = value.map((item, index) =>
    validateGitCall(item, `${description}[${index}]`),
  );
  for (let index = 0; index < result.length; index += 1) {
    if (result[index].order !== index) {
      return fail(
        "REDUCTION_INPUT",
        `${description} order must be contiguous at index ${index}`,
      );
    }
  }
  return result;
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
      "survivorExtras",
      "afterIds",
      "ledger",
      "perf",
      "predecessors",
      "supersedes",
    ],
    "proof",
  );
  requiredKeys(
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
      "survivorExtras",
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
  requiredKeys(capture, ["path", "sha256"], "proof.capture");
  const capturePath = safePath(capture.path, "proof.capture.path");
  const captureHash = sha256(capture.sha256, "proof.capture.sha256");

  const prefix = record(claim.removedPrefix, "proof.removedPrefix");
  exactKeys(
    prefix,
    ["sourceStart", "targetStart", "length", "records"],
    "proof.removedPrefix",
  );
  requiredKeys(
    prefix,
    ["sourceStart", "targetStart", "length", "records"],
    "proof.removedPrefix",
  );
  if (prefix.sourceStart !== 0 || prefix.targetStart !== 0) {
    return fail(
      "REDUCTION_INPUT",
      "exact-prefix/v1 proof must have sourceStart and targetStart at zero",
    );
  }
  const records = validateGitCalls(
    prefix.records,
    "proof.removedPrefix.records",
  );
  const length = nonNegativeInteger(prefix.length, "proof.removedPrefix.length");
  if (length !== records.length) {
    return fail(
      "REDUCTION_INPUT",
      "proof.removedPrefix.length must equal records.length",
    );
  }

  const stepMappings = mappings(claim.stepMappings, "proof.stepMappings");
  const mappedRemoved = new Set<string>();
  const mappedSurvivors = new Set<string>();
  for (const current of stepMappings) {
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
  const exactMappings = mappings(claim.exactMappings, "proof.exactMappings");
  for (const exact of exactMappings) {
    if (
      !stepMappings.some(
        (step) =>
          step.removed === exact.removed && step.survivor === exact.survivor,
      )
    ) {
      return fail(
        "REDUCTION_INPUT",
        "proof.exactMappings must be included in proof.stepMappings",
      );
    }
  }
  const aliasMappings = aliases(claim.aliasMappings, "proof.aliasMappings");
  const survivorExtras = uniqueIdentifiers(
    claim.survivorExtras,
    "proof.survivorExtras",
  );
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

  const countTransition = (
    value: unknown,
    description: string,
  ): CountTransition => {
    const item = record(value, description);
    return {
      expected: nonNegativeInteger(item.expected, `${description}.expected`),
      delta: signedInteger(item.delta, `${description}.delta`),
      post: nonNegativeInteger(item.post, `${description}.post`),
    };
  };
  const countReference = (
    value: unknown,
    description: string,
  ): CountTransition & { path: string } => {
    const item = record(value, description);
    exactKeys(item, ["path", "expected", "delta", "post"], description);
    requiredKeys(item, ["path", "expected", "delta", "post"], description);
    return {
      path: safePath(item.path, `${description}.path`),
      ...countTransition(item, description),
    };
  };
  const ledgerReference = (
    value: unknown,
    description: string,
  ): ExactPrefixClaim["ledger"] => {
    const item = record(value, description);
    exactKeys(
      item,
      ["path", "expected", "delta", "post", "tests", "files"],
      description,
    );
    requiredKeys(
      item,
      ["path", "expected", "delta", "post", "tests", "files"],
      description,
    );
    const tests = record(item.tests, `${description}.tests`);
    exactKeys(tests, ["expected", "delta", "post"], `${description}.tests`);
    requiredKeys(tests, ["expected", "delta", "post"], `${description}.tests`);
    const files = record(item.files, `${description}.files`);
    exactKeys(files, ["expected", "delta", "post"], `${description}.files`);
    requiredKeys(files, ["expected", "delta", "post"], `${description}.files`);
    return {
      path: safePath(item.path, `${description}.path`),
      ...countTransition(item, description),
      tests: countTransition(tests, `${description}.tests`),
      files: countTransition(files, `${description}.files`),
    };
  };
  const ledger = ledgerReference(claim.ledger, "proof.ledger");
  const perf = countReference(claim.perf, "proof.perf");
  for (const [name, reference] of [
    ["ledger", ledger],
    ["perf", perf],
  ] as const) {
    if (reference.post !== reference.expected + reference.delta) {
      return fail(
        "REDUCTION_INPUT",
        `proof.${name}.post must equal expected plus delta`,
      );
    }
    if (reference.delta !== -length) {
      return fail(
        "REDUCTION_INPUT",
        `proof.${name}.delta must equal the negative removed prefix length`,
      );
    }
  }
  for (const [name, reference] of [
    ["ledger.tests", ledger.tests],
    ["ledger.files", ledger.files],
  ] as const) {
    if (reference.post !== reference.expected + reference.delta) {
      return fail(
        "REDUCTION_INPUT",
        `proof.${name}.post must equal expected plus delta`,
      );
    }
  }
  if (ledger.files.delta !== -1) {
    return fail(
      "REDUCTION_INPUT",
      "proof.ledger.files.delta must equal the single removed contract file",
    );
  }
  return {
    type: REDUCTION_PROOF_TYPE,
    lifecycleId,
    capture: { path: capturePath, sha256: captureHash },
    removedContractId,
    survivorContractId,
    removedPrefix: {
      sourceStart: 0,
      targetStart: 0,
      length,
      records,
    },
    stepMappings,
    exactMappings,
    aliasMappings,
    survivorExtras,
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
  requiredKeys(item, ["path", "sha256", "bytes", "raw"], description);
  const raw = typeof item.raw === "string"
    ? item.raw
    : fail("REDUCTION_INPUT", `${description}.raw must be text`);
  const bytes = Buffer.byteLength(raw, "utf8");
  const hash = createHash("sha256").update(raw).digest("hex");
  const declaredBytes = nonNegativeInteger(item.bytes, `${description}.bytes`);
  const declaredHash = sha256(item.sha256, `${description}.sha256`);
  if (declaredBytes !== bytes || declaredHash !== hash) {
    return fail(
      "REDUCTION_INPUT",
      `${description} hash and byte count must describe raw`,
    );
  }
  return {
    path: safePath(item.path, `${description}.path`),
    sha256: declaredHash,
    bytes: declaredBytes,
    raw,
  };
}

export function validateNormalizedPilotReport(
  value: unknown,
  description = "report",
): NormalizedPilotReport {
  const report = record(value, description);
  exactKeys(report, ["testCounts", "spawnCounts", "gitCalls"], description);
  requiredKeys(report, ["testCounts", "spawnCounts", "gitCalls"], description);
  const counts = record(report.testCounts, `${description}.testCounts`);
  exactKeys(
    counts,
    ["total", "passed", "failed", "skipped"],
    `${description}.testCounts`,
  );
  requiredKeys(
    counts,
    ["total", "passed", "failed", "skipped"],
    `${description}.testCounts`,
  );
  const spawns = record(report.spawnCounts, `${description}.spawnCounts`);
  exactKeys(spawns, ["parent", "descendant"], `${description}.spawnCounts`);
  requiredKeys(spawns, ["parent", "descendant"], `${description}.spawnCounts`);
  const result = {
    testCounts: {
      total: nonNegativeInteger(counts.total, `${description}.testCounts.total`),
      passed: nonNegativeInteger(
        counts.passed,
        `${description}.testCounts.passed`,
      ),
      failed: nonNegativeInteger(
        counts.failed,
        `${description}.testCounts.failed`,
      ),
      skipped: nonNegativeInteger(
        counts.skipped,
        `${description}.testCounts.skipped`,
      ),
    },
    spawnCounts: {
      parent: nonNegativeInteger(spawns.parent, `${description}.spawnCounts.parent`),
      descendant: nonNegativeInteger(
        spawns.descendant,
        `${description}.spawnCounts.descendant`,
      ),
    },
    gitCalls: validateGitCalls(report.gitCalls, `${description}.gitCalls`),
  };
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

function equalJson(left: unknown, right: unknown): boolean {
  if (left === right) {
    return true;
  }
  if (Array.isArray(left) && Array.isArray(right)) {
    return (
      left.length === right.length &&
      left.every((value, index) => equalJson(value, right[index]))
    );
  }
  if (
    left !== null &&
    right !== null &&
    typeof left === "object" &&
    typeof right === "object" &&
    !Array.isArray(left) &&
    !Array.isArray(right)
  ) {
    const leftRecord = left as Record<string, unknown>;
    const rightRecord = right as Record<string, unknown>;
    const keys = Object.keys(leftRecord);
    return (
      keys.length === Object.keys(rightRecord).length &&
      keys.every(
        (key) =>
          key in rightRecord && equalJson(leftRecord[key], rightRecord[key]),
      )
    );
  }
  return false;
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
  requiredKeys(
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
  requiredKeys(
    inputs,
    ["manifest", "removedBaseline", "survivorBaseline", "runnerReport"],
    "inputs",
  );
  const baselines = record(certificate.baselines, "baselines");
  exactKeys(baselines, ["removed", "survivor"], "baselines");
  requiredKeys(baselines, ["removed", "survivor"], "baselines");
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
      removed: validateNormalizedPilotReport(
        baselines.removed,
        "baselines.removed",
      ),
      survivor: validateNormalizedPilotReport(
        baselines.survivor,
        "baselines.survivor",
      ),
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
  if (result.proof.survivorContractId === result.contract.id) {
    return fail(
      "REDUCTION_INPUT",
      "proof.survivorContractId must differ from contract.id",
    );
  }
  if (
    result.proof.removedPrefix.length !==
    result.baselines.removed.gitCalls.length
  ) {
    return fail(
      "REDUCTION_INPUT",
      "proof.removedPrefix.length must equal the complete removed baseline gitCalls length",
    );
  }
  if (
    !equalJson(
      result.proof.removedPrefix.records,
      result.baselines.removed.gitCalls,
    )
  ) {
    return fail(
      "REDUCTION_INPUT",
      "proof.removedPrefix.records must equal baselines.removed.gitCalls",
    );
  }

  let manifest: ContractManifest;
  try {
    manifest = JSON.parse(result.inputs.manifest.raw) as ContractManifest;
    manifest = validateContractManifest(manifest);
  } catch (error) {
    return fail(
      "REDUCTION_INPUT",
      `inputs.manifest.raw must contain the validating manifest: ${
        error instanceof Error ? error.message : String(error)
      }`,
    );
  }
  const manifestRemoved = manifest.contracts.find(
    (contract) => contract.id === result.proof.removedContractId,
  );
  const manifestSurvivor = manifest.contracts.find(
    (contract) => contract.id === result.proof.survivorContractId,
  );
  if (!manifestRemoved || !manifestSurvivor) {
    return fail(
      "REDUCTION_INPUT",
      "proof contract ids must bind to contracts in inputs.manifest.raw",
    );
  }
  if (!equalJson(manifestRemoved, result.contract)) {
    return fail(
      "REDUCTION_INPUT",
      "contract must equal the removed contract bound in inputs.manifest.raw",
    );
  }
  const stepIds = manifestRemoved.steps.map((step) => step.id);
  const survivorIds = new Set(manifestSurvivor.steps.map((step) => step.id));
  const stepSet = new Set(stepIds);
  if (new Set(stepIds).size !== stepIds.length) {
    return fail("REDUCTION_INPUT", "contract steps must have unique ids");
  }
  if (result.proof.stepMappings.length !== stepIds.length) {
    return fail(
      "REDUCTION_INPUT",
      "proof.stepMappings must be total over the removed contract steps",
    );
  }
  for (let index = 0; index < stepIds.length; index += 1) {
    if (result.proof.stepMappings[index].removed !== stepIds[index]) {
      return fail(
        "REDUCTION_INPUT",
        "proof.stepMappings must cover removed contract steps in order",
      );
    }
  }
  for (const extra of result.proof.survivorExtras) {
    if (!survivorIds.has(extra)) {
      return fail(
        "REDUCTION_INPUT",
        "proof.survivorExtras must contain only unmapped survivor steps",
      );
    }
  }
  // The capture contract is checked against the manifest survivor in the
  // capture script.  A standalone certificate still has to bind the
  // survivor id and keep all declared step ids well-formed.
  for (const mapping of result.proof.stepMappings) {
    if (!stepSet.has(mapping.removed)) {
      return fail(
        "REDUCTION_INPUT",
        `step mapping refers to missing removed step ${mapping.removed}`,
      );
    }
    if (!survivorIds.has(mapping.survivor)) {
      return fail(
        "REDUCTION_INPUT",
        `step mapping refers to missing survivor step ${mapping.survivor}`,
      );
    }
  }
  const expectedExtras = manifestSurvivor.steps
    .map((step) => step.id)
    .filter(
      (id) =>
        !result.proof.stepMappings.some((mapping) => mapping.survivor === id),
    );
  if (
    expectedExtras.length !== result.proof.survivorExtras.length ||
    expectedExtras.some(
      (id, index) => result.proof.survivorExtras[index] !== id,
    )
  ) {
    return fail(
      "REDUCTION_INPUT",
      "proof.survivorExtras must equal the unmapped survivor steps",
    );
  }
  return result;
}

function validateRunner(value: unknown): RunnerReportCapture {
  const runner = record(value, "runner");
  exactKeys(
    runner,
    ["parent", "descendant", "tests", "files", "unrecorded"],
    "runner",
  );
  requiredKeys(
    runner,
    ["parent", "descendant", "tests", "files", "unrecorded"],
    "runner",
  );
  const files = Array.isArray(runner.files)
    ? runner.files.map((item, index) =>
      safePath(item, `runner.files[${index}]`),
    )
    : fail("REDUCTION_INPUT", "runner.files must be an array");
  const sortedFiles = [...files].sort(codeUnitCompare);
  if (
    new Set(files).size !== files.length
    || files.some((file, index) => file !== sortedFiles[index])
  ) {
    return fail(
      "REDUCTION_INPUT",
      "runner.files must be unique and sorted by code unit",
    );
  }
  return {
    parent: nonNegativeInteger(runner.parent, "runner.parent"),
    descendant: nonNegativeInteger(runner.descendant, "runner.descendant"),
    tests: nonNegativeInteger(runner.tests, "runner.tests"),
    files,
    unrecorded: nonNegativeInteger(runner.unrecorded, "runner.unrecorded"),
  };
}

export function validateContractReduction(
  value: unknown,
): ContractReductionCapture {
  return validateCertificate(value);
}

export function validateExactPrefixProof(value: unknown): ExactPrefixClaim {
  return validateClaim(value);
}

function validateMappingFile(value: unknown): MappingFile {
  const mappingFile = record(value, "mapping file");
  exactKeys(mappingFile, MAPPING_FILE_KEYS, "mapping file");
  requiredKeys(mappingFile, MAPPING_FILE_KEYS, "mapping file");
  return {
    lifecycleId: identifier(mappingFile.lifecycleId, "mapping file.lifecycleId"),
    removedContractId: identifier(
      mappingFile.removedContractId,
      "mapping file.removedContractId",
    ),
    survivorContractId: identifier(
      mappingFile.survivorContractId,
      "mapping file.survivorContractId",
    ),
    stepMappings: mappings(
      mappingFile.stepMappings,
      "mapping file.stepMappings",
    ),
    exactMappings: mappings(
      mappingFile.exactMappings,
      "mapping file.exactMappings",
    ),
    aliasMappings: aliases(
      mappingFile.aliasMappings,
      "mapping file.aliasMappings",
    ),
    ledgerPath: safePath(mappingFile.ledgerPath, "mapping file.ledgerPath"),
    ledgerDelta: signedInteger(
      mappingFile.ledgerDelta,
      "mapping file.ledgerDelta",
    ),
    perfPath: safePath(mappingFile.perfPath, "mapping file.perfPath"),
    perfDelta: signedInteger(mappingFile.perfDelta, "mapping file.perfDelta"),
    predecessors: uniqueIdentifiers(
      mappingFile.predecessors,
      "mapping file.predecessors",
    ),
    supersedes: uniqueIdentifiers(
      mappingFile.supersedes,
      "mapping file.supersedes",
    ),
  };
}

export { validateMappingFile };
