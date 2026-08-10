import { createHash } from "node:crypto";
import { existsSync, readdirSync, readFileSync, realpathSync } from "node:fs";
import {
  assertSafeRepoRelativePath,
  resolveRepositoryPath,
} from "../test/support/repoRoot.js";
import { relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import {
  validateContractManifest,
  type ContractManifest,
  type ContractManifestStep,
} from "../test/contracts/dsl/manifest.js";
import type { NormalizedPilotReport } from "./verify-contract-pilot-parity.js";
import {
  hashContractReduction,
  validateContractReduction,
  validateExactPrefixProof,
  validateNormalizedPilotReport,
  type ContractReductionCapture,
  type ExactPrefixClaim,
} from "../test/contracts/dsl/reduction.js";
import {
  GENESIS_EVIDENCE_ROLES,
  deriveLaneTransitionDelta,
  foldLaneTransitions,
  hashLaneCheckpoint,
  hashLaneTransition,
  projectLaneRunnerReport,
  selectLaneCheckpointBridge,
  summarizeRunnerCapture,
  validateLaneCheckpoint,
  validateLaneTransition,
  validateLaneTransitionGenesis,
  type LaneCheckpointSidecar,
  type LaneTransitionEvidence,
  type LaneTransitionGenesis,
  type LaneRunnerEvidence,
  type LaneRemovedLedgerEvidence,
  type LaneTransitionSidecar,
  type LaneTransitionTotals,
} from "../test/contracts/dsl/laneTransition.js";

const CANONICAL_REDUCTION_DIRECTORY = "test/contracts/dsl/reductions";
const REDUCTION_CAPTURE_SUFFIX = ".capture.json";
const CANONICAL_LANE_TRANSITION_DIRECTORY =
  "test/contracts/dsl/lane-transitions";
const LANE_TRANSITION_GENESIS_PATH =
  `${CANONICAL_LANE_TRANSITION_DIRECTORY}/genesis.json`;
const LANE_TRANSITION_SUFFIX = ".transition.json";
const LANE_CHECKPOINT_SUFFIX = ".checkpoint.json";

export class ContractReductionVerificationError extends Error {
  readonly code: string;

  constructor(code: string, message: string) {
    super(`${code}: ${message}`);
    this.name = "ContractReductionVerificationError";
    this.code = code;
  }
}

function fail(code: string, message: string): never {
  throw new ContractReductionVerificationError(code, message);
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function record(
  value: unknown,
  description: string,
  code: string,
): Record<string, unknown> {
  if (!isRecord(value)) {
    return fail(code, `${description} must be an object`);
  }
  return value;
}

function sameJson(left: unknown, right: unknown): boolean {
  if (Object.is(left, right)) {
    return true;
  }
  if (Array.isArray(left) && Array.isArray(right)) {
    return left.length === right.length
      && left.every((value, index) => sameJson(value, right[index]));
  }
  if (isRecord(left) && isRecord(right)) {
    const leftKeys = Object.keys(left);
    const rightKeys = Object.keys(right);
    return leftKeys.length === rightKeys.length
      && leftKeys.every((key) => key in right && sameJson(left[key], right[key]));
  }
  return false;
}

function jsonFile(path: string, root: string, description: string): unknown {
  let bytes: Buffer;
  try {
    bytes = readFileSync(resolveRepositoryPath(path, root));
  } catch (error) {
    return fail(
      "REDUCTION_VERIFY_INPUT",
      `${description} cannot be read: ${error instanceof Error ? error.message : String(error)}`,
    );
  }
  try {
    return JSON.parse(bytes.toString("utf8"));
  } catch (error) {
    return fail(
      "REDUCTION_VERIFY_INPUT",
      `${description} is not valid JSON: ${error instanceof Error ? error.message : String(error)}`,
    );
  }
}

function readCertificate(
  certificatePath: string,
  root: string,
): ContractReductionCapture {
  if (typeof root !== "string" || root.length === 0) {
    return fail("REDUCTION_VERIFY_INPUT", "root must be an explicit non-empty path");
  }
  let relativePath: string;
  try {
    relativePath = assertSafeRepoRelativePath(
      certificatePath,
      "certificate path",
    );
  } catch (error) {
    return fail(
      "REDUCTION_VERIFY_CAPTURE_PATH",
      error instanceof Error ? error.message : String(error),
    );
  }
  let raw: string;
  try {
    raw = readFileSync(resolveRepositoryPath(relativePath, root), "utf8");
  } catch (error) {
    return fail(
      "REDUCTION_VERIFY_INPUT",
      `certificate cannot be read: ${error instanceof Error ? error.message : String(error)}`,
    );
  }
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch (error) {
    return fail(
      "REDUCTION_VERIFY_INPUT",
      `certificate is not valid JSON: ${error instanceof Error ? error.message : String(error)}`,
    );
  }
  const certificate = validateContractReduction(parsed);
  if (certificate.proof.capture.path !== relativePath) {
    return fail(
      "REDUCTION_VERIFY_CAPTURE_PATH",
      `proof.capture.path must equal ${relativePath}`,
    );
  }
  const expectedHash = hashContractReduction(certificate);
  if (certificate.proof.capture.sha256 !== expectedHash) {
    return fail(
      "REDUCTION_VERIFY_CAPTURE_HASH",
      "proof.capture.sha256 does not match the authoritative certificate hash",
    );
  }
  return certificate;
}

function parseManifest(raw: string, description: string): ContractManifest {
  try {
    return validateContractManifest(JSON.parse(raw) as ContractManifest);
  } catch (error) {
    return fail(
      "REDUCTION_VERIFY_MANIFEST",
      `${description} is invalid: ${error instanceof Error ? error.message : String(error)}`,
    );
  }
}

function verifyInput(
  input: ContractReductionCapture["inputs"]["manifest"],
  root: string,
  description: string,
): Buffer {
  let bytes: Buffer;
  try {
    bytes = readFileSync(resolveRepositoryPath(input.path, root));
  } catch (error) {
    return fail(
      "REDUCTION_VERIFY_INPUT",
      `${description} cannot be read: ${error instanceof Error ? error.message : String(error)}`,
    );
  }
  const hash = createHash("sha256").update(bytes).digest("hex");
  if (
    input.bytes !== bytes.length
    || input.sha256 !== hash
    || input.raw !== bytes.toString("utf8")
  ) {
    return fail(
      "REDUCTION_VERIFY_INPUT",
      `${description} no longer matches its captured raw bytes and hash`,
    );
  }
  return bytes;
}

function verifyCapturedBaseline(
  certificate: ContractReductionCapture,
  name: "removedBaseline" | "survivorBaseline",
  description: string,
): NormalizedPilotReport {
  try {
    const parsed = validateNormalizedPilotReport(
      JSON.parse(certificate.inputs[name].raw),
      description,
    );
    const expected = name === "removedBaseline"
      ? certificate.baselines.removed
      : certificate.baselines.survivor;
    if (!sameJson(parsed, expected)) {
      return fail(
        "REDUCTION_VERIFY_BASELINE",
        `${description} differs from its captured normalized report`,
      );
    }
    return parsed;
  } catch (error) {
    if (error instanceof ContractReductionVerificationError) {
      throw error;
    }
    return fail(
      "REDUCTION_VERIFY_BASELINE",
      `${description} is invalid: ${error instanceof Error ? error.message : String(error)}`,
    );
  }
}

type SemanticField =
  | "category"
  | "source"
  | "fixtureId"
  | "parameters"
  | "facets"
  | "dependsOn"
  | "obligations";

const SEMANTIC_FIELDS: readonly SemanticField[] = [
  "category",
  "source",
  "fixtureId",
  "parameters",
  "facets",
  "dependsOn",
  "obligations",
];

function stepField(step: ContractManifestStep, field: SemanticField): unknown {
  switch (field) {
    case "category":
      return step.category;
    case "source":
      return step.source;
    case "fixtureId":
      return step.fixtureId;
    case "parameters":
      return step.parameters;
    case "facets":
      return step.facets;
    case "dependsOn":
      return step.dependsOn;
    case "obligations":
      return step.obligations;
  }
}

function semanticFailureCode(field: SemanticField): string {
  return `REDUCTION_VERIFY_SEMANTIC_${field.toUpperCase()}`;
}

function canonicalStringSet(values: readonly string[]): string[] {
  return [...new Set(values)].sort();
}

function sameCanonicalStringSet(left: readonly string[], right: readonly string[]): boolean {
  return sameJson(canonicalStringSet(left), canonicalStringSet(right));
}

function mappedDependencies(
  removedStep: ContractManifestStep,
  mappingByRemoved: ReadonlyMap<string, string>,
): string[] {
  return canonicalStringSet(removedStep.dependsOn.map((dependency) => {
    const mapped = mappingByRemoved.get(dependency);
    if (!mapped) {
      return fail(
        "REDUCTION_VERIFY_SEMANTIC_DEPENDSON",
        `${removedStep.id} depends on unmapped removed step ${dependency}`,
      );
    }
    return mapped;
  }));
}

function unionSemanticSet(
  capturedSurvivorStep: ContractManifestStep,
  removedStep: ContractManifestStep,
  field: "facets" | "obligations",
): string[] {
  return canonicalStringSet([
    ...capturedSurvivorStep[field],
    ...removedStep[field],
  ]);
}

function verifySourceAnchor(
  step: ContractManifestStep,
  root: string,
): void {
  let sourcePath: string;
  try {
    sourcePath = assertSafeRepoRelativePath(
      step.source.file,
      `source file for ${step.id}`,
    );
  } catch (error) {
    return fail(
      "REDUCTION_VERIFY_SOURCE_FILE",
      error instanceof Error ? error.message : String(error),
    );
  }
  let lines: string[];
  try {
    lines = readFileSync(resolveRepositoryPath(sourcePath, root), "utf8")
      .split(/\r?\n/u);
  } catch (error) {
    return fail(
      "REDUCTION_VERIFY_SOURCE_FILE",
      `${sourcePath} cannot be read: ${error instanceof Error ? error.message : String(error)}`,
    );
  }
  if (
    step.source.line < 1
    || step.source.line > lines.length
    || lines[step.source.line - 1] === undefined
  ) {
    return fail(
      "REDUCTION_VERIFY_SOURCE_RANGE",
      `${sourcePath}:${step.source.line} is outside the source file`,
    );
  }
  if (lines[step.source.line - 1] !== step.source.evidence) {
    return fail(
      "REDUCTION_VERIFY_SOURCE_IDENTITY",
      `${sourcePath}:${step.source.line} no longer has its captured source identity`,
    );
  }
}

function mappingKey(removed: string, survivor: string): string {
  return `${removed}\u0000${survivor}`;
}

function verifyMappings(
  certificate: ContractReductionCapture,
  removed: ContractManifest["contracts"][number],
  survivor: ContractManifest["contracts"][number],
  capturedSurvivor: ContractManifest["contracts"][number],
  root: string,
  state: "pre" | "post" | "historical",
): void {
  const mappingByRemoved = new Map<string, string>();
  for (const mapping of certificate.proof.stepMappings) {
    mappingByRemoved.set(mapping.removed, mapping.survivor);
  }

  const aliases = new Map<string, Set<SemanticField>>();
  for (const alias of certificate.proof.aliasMappings) {
    const pair = mappingKey(alias.removed, alias.survivor);
    if (!mappingByRemoved.has(alias.removed) || mappingByRemoved.get(alias.removed) !== alias.survivor) {
      return fail(
        "REDUCTION_VERIFY_ALIAS",
        "aliasMappings must refer to a declared step mapping",
      );
    }
    const fields = aliases.get(pair) ?? new Set<SemanticField>();
    if (fields.has(alias.field)) {
      return fail(
        "REDUCTION_VERIFY_ALIAS",
        "aliasMappings must not repeat a semantic field for a mapping",
      );
    }
    fields.add(alias.field);
    aliases.set(pair, fields);
  }

  const liveAnchoredSteps = state === "pre"
    ? [...removed.steps, ...survivor.steps]
    : survivor.steps;
  for (const step of liveAnchoredSteps) {
    verifySourceAnchor(step, root);
  }
  for (const extraId of certificate.proof.survivorExtras) {
    const capturedExtra = capturedSurvivor.steps.find((step) => step.id === extraId);
    const liveExtra = survivor.steps.find((step) => step.id === extraId);
    if (!capturedExtra || !liveExtra || !sameJson(capturedExtra, liveExtra)) {
      return fail(
        "REDUCTION_VERIFY_SURVIVOR_EXTRA",
        `unmapped survivor step ${extraId} no longer matches its captured semantics`,
      );
    }
  }
  const expectedSurvivorIds = new Set([
    ...certificate.proof.stepMappings.map((mapping) => mapping.survivor),
    ...certificate.proof.survivorExtras,
  ]);
  if (
    survivor.steps.length !== expectedSurvivorIds.size
    || survivor.steps.some((step) => !expectedSurvivorIds.has(step.id))
  ) {
    return fail(
      "REDUCTION_VERIFY_SURVIVOR_EXTRA",
      "live survivor steps must equal mapped steps plus captured survivor extras",
    );
  }

  for (const mapping of certificate.proof.stepMappings) {
    const removedStep = removed.steps.find((step) => step.id === mapping.removed);
    const survivorStep = survivor.steps.find((step) => step.id === mapping.survivor);
    const capturedSurvivorStep = capturedSurvivor.steps.find(
      (step) => step.id === mapping.survivor,
    );
    if (!removedStep || !survivorStep || !capturedSurvivorStep) {
      return fail(
        "REDUCTION_VERIFY_MAPPING",
        `${mapping.removed} -> ${mapping.survivor} must bind to removed, survivor, and captured survivor steps`,
      );
    }
    if (!sameJson(survivorStep.source, capturedSurvivorStep.source)) {
      return fail(
        "REDUCTION_VERIFY_SEMANTIC_SOURCE",
        `source for ${mapping.survivor} must retain its captured survivor anchor`,
      );
    }
    if (survivorStep.fixtureId !== capturedSurvivorStep.fixtureId) {
      return fail(
        "REDUCTION_VERIFY_SEMANTIC_FIXTUREID",
        `fixtureId for ${mapping.survivor} must retain its captured survivor identity`,
      );
    }
    const exempt = aliases.get(mappingKey(mapping.removed, mapping.survivor))
      ?? new Set<SemanticField>();
    const fieldsWithMechanicalRules = new Set<SemanticField>([
      "source",
      "fixtureId",
      "dependsOn",
      "facets",
      "obligations",
    ]);
    for (const field of SEMANTIC_FIELDS) {
      if (fieldsWithMechanicalRules.has(field)) {
        continue;
      }
      if (!sameJson(stepField(removedStep, field), stepField(survivorStep, field))) {
        return fail(
          semanticFailureCode(field),
          `${field} differs for ${mapping.removed} -> ${mapping.survivor}`,
        );
      }
    }
    if (
      state !== "pre"
      && !sameCanonicalStringSet(
        survivorStep.dependsOn,
        [
          ...capturedSurvivorStep.dependsOn,
          ...mappedDependencies(removedStep, mappingByRemoved),
        ],
      )
    ) {
      return fail(
        "REDUCTION_VERIFY_SEMANTIC_DEPENDSON",
        `dependsOn for ${mapping.removed} -> ${mapping.survivor} must equal the captured survivor dependencies plus removed dependencies transformed through proof.stepMappings`,
      );
    }
    for (const field of ["facets", "obligations"] as const) {
      if (
        state !== "pre"
        &&
        !sameJson(survivorStep[field], unionSemanticSet(capturedSurvivorStep, removedStep, field))
        && !exempt.has(field)
      ) {
        return fail(
          semanticFailureCode(field),
          `${field} for ${mapping.removed} -> ${mapping.survivor} must equal the stable union of captured survivor and sealed removed values`,
        );
      }
    }
  }

  for (const exact of certificate.proof.exactMappings) {
    const removedStep = removed.steps.find((step) => step.id === exact.removed)!;
    const survivorStep = survivor.steps.find((step) => step.id === exact.survivor)!;
    const capturedSurvivorStep = capturedSurvivor.steps.find(
      (step) => step.id === exact.survivor,
    )!;
    if (
      !sameJson(removedStep.category, survivorStep.category)
      || !sameJson(removedStep.parameters, survivorStep.parameters)
      || !sameCanonicalStringSet(removedStep.facets, capturedSurvivorStep.facets)
      || !sameCanonicalStringSet(
        removedStep.obligations,
        capturedSurvivorStep.obligations,
      )
    ) {
      return fail(
        "REDUCTION_VERIFY_EXACT_MAPPING",
        "exactMappings must be machine-equal semantic mappings",
      );
    }
  }
}

function numberField(value: unknown, description: string): number {
  if (
    typeof value !== "number"
    || !Number.isSafeInteger(value)
    || value < 0
  ) {
    return fail("REDUCTION_VERIFY_ARITHMETIC", `${description} must be a non-negative safe integer`);
  }
  return value;
}

function verifyLedger(
  certificate: ContractReductionCapture,
  root: string,
  state: "pre" | "post",
): { sum: number; count: number; tests: number; files: string[] } {
  const ledger = record(
    jsonFile(certificate.proof.ledger.path, root, "ledger"),
    "ledger",
    "REDUCTION_VERIFY_LEDGER",
  );
  const files = record(ledger.files, "ledger.files", "REDUCTION_VERIFY_LEDGER");
  const spawnsByFile = new Map<string, number>();
  let sum = 0;
  let tests = 0;
  let count = 0;
  for (const [file, value] of Object.entries(files)) {
    const entry = record(value, `ledger.files.${file}`, "REDUCTION_VERIFY_LEDGER");
    const spawns = numberField(entry.spawns, `ledger.files.${file}.spawns`);
    spawnsByFile.set(file, spawns);
    sum += spawns;
    tests += numberField(entry.tests, `ledger.files.${file}.tests`);
    count += 1;
  }
  const laneSpawns = numberField(ledger.laneSpawns, "ledger.laneSpawns");
  if (sum !== laneSpawns) {
    return fail(
      "REDUCTION_VERIFY_LEDGER",
      `ledger laneSpawns ${laneSpawns} does not equal entry sum ${sum}`,
    );
  }
  const expectedSpawns = state === "pre"
    ? certificate.proof.ledger.expected
    : certificate.proof.ledger.post;
  const expectedTests = state === "pre"
    ? certificate.proof.ledger.tests.expected
    : certificate.proof.ledger.tests.post;
  const expectedFiles = state === "pre"
    ? certificate.proof.ledger.files.expected
    : certificate.proof.ledger.files.post;
  if (state === "pre" && sum !== expectedSpawns) {
    return fail(
      "REDUCTION_VERIFY_LEDGER",
      `current ledger sum does not equal proof.ledger.${state === "pre" ? "expected" : "post"}`,
    );
  }
  if (state === "pre" && (tests !== expectedTests || count !== expectedFiles)) {
    return fail(
      "REDUCTION_VERIFY_LEDGER",
      "current ledger file and test totals do not equal the proof targets",
    );
  }
  const removedSpawns = spawnsByFile.get(certificate.contract.source.file);
  if (state === "pre") {
    if (removedSpawns !== certificate.proof.removedPrefix.length) {
      return fail(
        "REDUCTION_VERIFY_LEDGER",
        "removed contract ledger cost does not equal the complete removed prefix",
      );
    }
    const removed = record(
      files[certificate.contract.source.file],
      `ledger.files.${certificate.contract.source.file}`,
      "REDUCTION_VERIFY_LEDGER",
    );
    const removedTests = numberField(
      removed.tests,
      `ledger.files.${certificate.contract.source.file}.tests`,
    );
    if (certificate.proof.ledger.tests.delta !== -removedTests) {
      return fail(
        "REDUCTION_VERIFY_LEDGER",
        "proof ledger test delta does not equal the removed ledger entry",
      );
    }
  } else if (removedSpawns !== undefined) {
    return fail(
      "REDUCTION_VERIFY_LEDGER",
      "post-reduction ledger must not retain the removed contract file",
    );
  }
  if (
    certificate.proof.ledger.expected + certificate.proof.ledger.delta
      !== certificate.proof.ledger.post
    || certificate.proof.ledger.delta !== -certificate.proof.removedPrefix.length
  ) {
    return fail(
      "REDUCTION_VERIFY_LEDGER",
      "proof ledger expected, delta, and post do not describe the removed prefix",
    );
  }
  return { sum, count, tests, files: Object.keys(files).sort() };
}

function verifyPerf(
  certificate: ContractReductionCapture,
  root: string,
  ledgerCount: number,
  state: "pre" | "post",
): number {
  const budget = record(
    jsonFile(certificate.proof.perf.path, root, "performance budget"),
    "performance budget",
    "REDUCTION_VERIFY_PERF",
  );
  const contracts = record(
    budget.contracts,
    "performance budget.contracts",
    "REDUCTION_VERIFY_PERF",
  );
  const baseline = numberField(
    contracts.laneSpawnBaseline,
    "performance budget.contracts.laneSpawnBaseline",
  );
  if (!Array.isArray(contracts.ceilingRaises)) {
    return fail(
      "REDUCTION_VERIFY_PERF",
      "performance budget ceilingRaises must be an array",
    );
  }
  let raises = 0;
  for (const [index, value] of contracts.ceilingRaises.entries()) {
    const raise = record(
      value,
      `performance budget.contracts.ceilingRaises[${index}]`,
      "REDUCTION_VERIFY_PERF",
    );
    raises += numberField(
      raise.spawns,
      `performance budget.contracts.ceilingRaises[${index}].spawns`,
    );
  }
  const fileCount = numberField(
    contracts.laneFileCount,
    "performance budget.contracts.laneFileCount",
  );
  const ceiling = baseline + raises;
  if (fileCount !== ledgerCount) {
    return fail(
      "REDUCTION_VERIFY_PERF",
      "performance laneFileCount does not equal the live ledger file count",
    );
  }
  const expectedCeiling = state === "pre"
    ? certificate.proof.perf.expected
    : certificate.proof.perf.post;
  if (state === "pre" && ceiling !== expectedCeiling) {
    return fail(
      "REDUCTION_VERIFY_PERF",
      `live performance ceiling does not equal proof.perf.${state === "pre" ? "expected" : "post"}`,
    );
  }
  if (
    certificate.proof.perf.expected + certificate.proof.perf.delta
      !== certificate.proof.perf.post
    || certificate.proof.perf.delta !== -certificate.proof.removedPrefix.length
  ) {
    return fail(
      "REDUCTION_VERIFY_PERF",
      "proof performance expected, delta, and post do not describe the removed prefix",
    );
  }
  return ceiling;
}

function verifyRunner(
  certificate: ContractReductionCapture,
  preManifest: ContractManifest,
  ledger: { tests: number; files: string[] } | undefined,
  state: "pre" | "post",
): void {
  if (certificate.runner.unrecorded !== 0) {
    return fail(
      "REDUCTION_VERIFY_RUNNER",
      "captured runner report contains unrecorded git spawns",
    );
  }
  const allFiles = preManifest.contracts.map((contract) => contract.source.file);
  if (state === "pre" && ledger && certificate.runner.tests !== ledger.tests) {
    return fail(
      "REDUCTION_VERIFY_RUNNER",
      "captured runner test count does not equal the live ledger test sum",
    );
  }
  if (state === "pre" && ledger && !sameJson([...certificate.runner.files].sort(), ledger.files)) {
    return fail(
      "REDUCTION_VERIFY_RUNNER",
      "captured runner files do not equal the live ledger file set",
    );
  }
  if (
    state === "post"
    && (
      certificate.runner.tests !== certificate.proof.ledger.tests.expected
      || certificate.runner.files.length !== certificate.proof.ledger.files.expected
    )
  ) {
    return fail(
      "REDUCTION_VERIFY_RUNNER",
      "captured pre-reduction runner evidence does not match proof ledger targets",
    );
  }
  const runnerFiles = new Set(certificate.runner.files);
  if (allFiles.some((file) => !runnerFiles.has(file))) {
    return fail(
      "REDUCTION_VERIFY_RUNNER",
      "captured runner files do not include the current pre-reduction manifest",
    );
  }
  const postFiles = certificate.proof.afterIds.map((id) => {
    const contract = preManifest.contracts.find((item) => item.id === id);
    if (!contract) {
      return fail("REDUCTION_VERIFY_RUNNER", `afterIds refers to missing contract ${id}`);
    }
    return contract.source.file;
  });
  const removedFile = preManifest.contracts.find(
    (contract) => contract.id === certificate.proof.removedContractId,
  )?.source.file;
  const impliedPostFiles = allFiles.filter((file) => file !== removedFile);
  if (!sameJson(postFiles, impliedPostFiles)) {
    return fail(
      "REDUCTION_VERIFY_RUNNER",
      "afterIds does not imply the captured post-reduction file set",
    );
  }
  if (certificate.runner.parent > certificate.proof.perf.expected) {
    return fail(
      "REDUCTION_VERIFY_RUNNER",
      "captured runner parent count exceeds the pre-reduction performance ceiling",
    );
  }
}

function lifecycleClaim(value: unknown, index: number): ExactPrefixClaim {
  try {
    return validateExactPrefixProof(value);
  } catch (error) {
    return fail(
      "REDUCTION_VERIFY_LIFECYCLE_MALFORMED",
      `lifecycle claim ${index} is invalid: ${error instanceof Error ? error.message : String(error)}`,
    );
  }
}

export function verifyContractReductionLifecycle(
  values: readonly unknown[],
): void {
  if (!Array.isArray(values)) {
    return fail(
      "REDUCTION_VERIFY_LIFECYCLE_MALFORMED",
      "lifecycle claims must be an explicit array",
    );
  }
  const claims = values.map((value, index) => lifecycleClaim(value, index));
  const ids = new Set<string>();
  for (const claim of claims) {
    if (ids.has(claim.lifecycleId)) {
      return fail(
        "REDUCTION_VERIFY_LIFECYCLE_DUPLICATE_ID",
        `duplicate lifecycle id ${claim.lifecycleId}`,
      );
    }
    ids.add(claim.lifecycleId);
  }

  const edges = new Map<string, string[]>();
  for (const claim of claims) {
    const overlap = claim.predecessors.some((id) => claim.supersedes.includes(id));
    if (
      claim.predecessors.includes(claim.lifecycleId)
      || claim.supersedes.includes(claim.lifecycleId)
      || overlap
    ) {
      return fail(
        "REDUCTION_VERIFY_LIFECYCLE_CONTRADICTION",
        `contradictory lifecycle relations for ${claim.lifecycleId}`,
      );
    }
    const relations = [...claim.predecessors, ...claim.supersedes];
    for (const relation of relations) {
      if (!ids.has(relation)) {
        return fail(
          "REDUCTION_VERIFY_LIFECYCLE_ORPHAN",
          `${claim.lifecycleId} refers to missing lifecycle ${relation}`,
        );
      }
    }
    edges.set(claim.lifecycleId, relations);
  }

  const visiting = new Set<string>();
  const visited = new Set<string>();
  const visit = (id: string): void => {
    if (visiting.has(id)) {
      return fail(
        "REDUCTION_VERIFY_LIFECYCLE_CYCLE",
        `lifecycle relation cycle includes ${id}`,
      );
    }
    if (visited.has(id)) {
      return;
    }
    visiting.add(id);
    for (const next of edges.get(id) ?? []) {
      visit(next);
    }
    visiting.delete(id);
    visited.add(id);
  };
  for (const claim of claims) {
    visit(claim.lifecycleId);
  }

  const retired = new Set<string>();
  for (const claim of claims) {
    for (const superseded of claim.supersedes) {
      retired.add(superseded);
    }
  }
  const owners = new Map<string, string[]>();
  for (const claim of claims) {
    if (retired.has(claim.lifecycleId)) {
      continue;
    }
    const current = owners.get(claim.removedContractId) ?? [];
    current.push(claim.lifecycleId);
    owners.set(claim.removedContractId, current);
  }
  for (const [contractId, ownerIds] of owners) {
    if (ownerIds.length > 1) {
      return fail(
        "REDUCTION_VERIFY_LIFECYCLE_ACTIVE_OWNER",
        `removed contract ${contractId} has active lifecycle owners ${ownerIds.join(", ")}`,
      );
    }
  }
}

export function reductionVerificationFrontier(
  values: readonly unknown[],
): string[] {
  const claims = values.map((value, index) => lifecycleClaim(value, index));
  verifyContractReductionLifecycle(claims);
  const historical = new Set(
    claims.flatMap((claim) => [...claim.predecessors, ...claim.supersedes]),
  );
  return claims
    .filter((claim) => !historical.has(claim.lifecycleId))
    .map((claim) => claim.lifecycleId)
    .sort();
}

export function reductionSemanticHistory(
  values: readonly unknown[],
): string[] {
  const claims = values.map((value, index) => lifecycleClaim(value, index));
  verifyContractReductionLifecycle(claims);
  const predecessors = new Set(claims.flatMap((claim) => claim.predecessors));
  const superseded = new Set(claims.flatMap((claim) => claim.supersedes));
  return claims
    .filter(
      (claim) =>
        predecessors.has(claim.lifecycleId)
        && !superseded.has(claim.lifecycleId),
    )
    .map((claim) => claim.lifecycleId)
    .sort();
}

function verifyLiveBaselines(
  certificate: ContractReductionCapture,
  root: string,
): NormalizedPilotReport {
  verifyCapturedBaseline(
    certificate,
    "removedBaseline",
    "captured removed baseline",
  );
  verifyCapturedBaseline(
    certificate,
    "survivorBaseline",
    "captured survivor baseline",
  );
  const removedBytes = verifyInput(
    certificate.inputs.removedBaseline,
    root,
    "removed baseline input",
  );
  const survivorBytes = verifyInput(
    certificate.inputs.survivorBaseline,
    root,
    "survivor baseline input",
  );
  let removed: NormalizedPilotReport;
  let survivor: NormalizedPilotReport;
  try {
    removed = validateNormalizedPilotReport(
      JSON.parse(removedBytes.toString("utf8")),
      "live removed baseline",
    );
    survivor = validateNormalizedPilotReport(
      JSON.parse(survivorBytes.toString("utf8")),
      "live survivor baseline",
    );
  } catch (error) {
    return fail(
      "REDUCTION_VERIFY_BASELINE",
      `live baseline is invalid: ${error instanceof Error ? error.message : String(error)}`,
    );
  }
  if (
    !sameJson(removed, certificate.baselines.removed)
    || !sameJson(survivor, certificate.baselines.survivor)
  ) {
    return fail(
      "REDUCTION_VERIFY_BASELINE",
      "live baselines differ from their captured normalized reports",
    );
  }
  return survivor;
}

function verifyExactPrefix(
  certificate: ContractReductionCapture,
  survivorBaseline: NormalizedPilotReport,
): void {
  if (survivorBaseline.gitCalls.length < certificate.proof.removedPrefix.length) {
    return fail(
      "REDUCTION_VERIFY_PREFIX_LENGTH",
      "survivor baseline is shorter than the claimed removed prefix",
    );
  }
  const prefix = certificate.proof.removedPrefix.records;
  const survivorPrefix = survivorBaseline.gitCalls.slice(0, prefix.length);
  for (let index = 0; index < prefix.length; index += 1) {
    if (!sameJson(prefix[index], survivorPrefix[index])) {
      return fail(
        "REDUCTION_VERIFY_PREFIX_RECORD",
        `survivor prefix record differs at ${index}`,
      );
    }
  }
}

export function verifyRetainedReductionSemantics(
  certificatePath: string,
  root: string,
): void {
  const certificate = readCertificate(certificatePath, root);
  const capturedManifest = parseManifest(
    certificate.inputs.manifest.raw,
    "captured manifest input",
  );
  verifyExactPrefix(certificate, verifyLiveBaselines(certificate, root));
  const currentManifest = parseManifest(
    readFileSync(
      resolveRepositoryPath(certificate.inputs.manifest.path, root),
      "utf8",
    ),
    "live manifest input",
  );
  const capturedSurvivor = capturedManifest.contracts.find(
    (contract) => contract.id === certificate.proof.survivorContractId,
  );
  const liveSurvivor = currentManifest.contracts.find(
    (contract) => contract.id === certificate.proof.survivorContractId,
  );
  if (!capturedSurvivor || !liveSurvivor) {
    return fail(
      "REDUCTION_VERIFY_POST_STATE",
      "historical predecessor must retain its survivor contract",
    );
  }
  verifyMappings(
    certificate,
    certificate.contract,
    liveSurvivor,
    capturedSurvivor,
    root,
    "historical",
  );
}

export function verifyContractReduction(
  certificatePath: string,
  root: string,
): void {
  const certificate = readCertificate(certificatePath, root);
  const capturedManifest = parseManifest(
    certificate.inputs.manifest.raw,
    "captured manifest input",
  );
  const survivorBaseline = verifyLiveBaselines(certificate, root);
  let liveManifestBytes: Buffer;
  try {
    liveManifestBytes = readFileSync(
      resolveRepositoryPath(certificate.inputs.manifest.path, root),
    );
  } catch (error) {
    return fail(
      "REDUCTION_VERIFY_INPUT",
      `manifest input cannot be read: ${error instanceof Error ? error.message : String(error)}`,
    );
  }
  const currentManifest = parseManifest(
    liveManifestBytes.toString("utf8"),
    "live manifest input",
  );
  const preState = sameJson(currentManifest, capturedManifest);
  if (preState) {
    verifyInput(certificate.inputs.manifest, root, "manifest input");
    verifyInput(certificate.inputs.runnerReport, root, "runner report input");
  }

  if (survivorBaseline.gitCalls.length < certificate.proof.removedPrefix.length) {
    return fail(
      "REDUCTION_VERIFY_PREFIX_LENGTH",
      "survivor baseline is shorter than the claimed removed prefix",
    );
  }
  const prefix = certificate.proof.removedPrefix.records;
  const survivorPrefix = survivorBaseline.gitCalls.slice(0, prefix.length);
  for (let index = 0; index < prefix.length; index += 1) {
    const expected = prefix[index];
    const actual = survivorPrefix[index];
    if (expected.order !== actual.order) {
      return fail("REDUCTION_VERIFY_PREFIX_ORDER", `survivor prefix order differs at ${index}`);
    }
    if (!sameJson(expected.argv, actual.argv)) {
      return fail("REDUCTION_VERIFY_PREFIX_ARGV", `survivor prefix argv differs at ${index}`);
    }
    if (expected.stateId !== actual.stateId) {
      return fail("REDUCTION_VERIFY_PREFIX_STATE_ID", `survivor prefix stateId differs at ${index}`);
    }
    if (expected.outputId !== actual.outputId) {
      return fail("REDUCTION_VERIFY_PREFIX_OUTPUT_ID", `survivor prefix outputId differs at ${index}`);
    }
    if (expected.key !== actual.key) {
      return fail("REDUCTION_VERIFY_PREFIX_KEY", `survivor prefix key differs at ${index}`);
    }
    if (expected.status !== actual.status) {
      return fail("REDUCTION_VERIFY_PREFIX_STATUS", `survivor prefix status differs at ${index}`);
    }
    if (expected.stdoutBytes !== actual.stdoutBytes) {
      return fail("REDUCTION_VERIFY_PREFIX_STDOUT_BYTES", `survivor prefix stdoutBytes differs at ${index}`);
    }
    if (expected.stderrBytes !== actual.stderrBytes) {
      return fail("REDUCTION_VERIFY_PREFIX_STDERR_BYTES", `survivor prefix stderrBytes differs at ${index}`);
    }
    if (expected.origin !== actual.origin) {
      return fail("REDUCTION_VERIFY_PREFIX_ORIGIN", `survivor prefix origin differs at ${index}`);
    }
    if (expected.builder !== actual.builder) {
      return fail("REDUCTION_VERIFY_PREFIX_BUILDER", `survivor prefix builder differs at ${index}`);
    }
  }

  let removedContract: ContractManifest["contracts"][number] | undefined;
  let survivorContract: ContractManifest["contracts"][number] | undefined;
  const capturedSurvivor = capturedManifest.contracts.find(
    (contract) => contract.id === certificate.proof.survivorContractId,
  );
  let state: "pre" | "post";
  if (preState) {
    state = "pre";
    removedContract = currentManifest.contracts.find(
      (contract) => contract.id === certificate.proof.removedContractId,
    );
    survivorContract = currentManifest.contracts.find(
      (contract) => contract.id === certificate.proof.survivorContractId,
    );
    const expectedAfterIds = currentManifest.contracts
      .map((contract) => contract.id)
      .filter((id) => id !== certificate.proof.removedContractId);
    if (!sameJson(certificate.proof.afterIds, expectedAfterIds)) {
      return fail(
        "REDUCTION_VERIFY_AFTER_IDS",
        "proof.afterIds does not describe the current post-reduction contract set",
      );
    }
  } else {
    state = "post";
    const liveIds = currentManifest.contracts.map((contract) => contract.id);
    removedContract = certificate.contract;
    survivorContract = currentManifest.contracts.find(
      (contract) => contract.id === certificate.proof.survivorContractId,
    );
    if (
      !sameJson(liveIds, certificate.proof.afterIds)
      || currentManifest.contracts.some(
        (contract) => contract.id === certificate.proof.removedContractId,
      )
      || !survivorContract
    ) {
      return fail(
        "REDUCTION_VERIFY_POST_STATE",
        "live manifest must equal proof.afterIds, omit the removed contract, and retain the survivor",
      );
    }
  }
  if (!removedContract || !survivorContract || !capturedSurvivor) {
    return fail(
      "REDUCTION_VERIFY_AFTER_IDS",
      "proof contract ids must bind to the live reduction state",
    );
  }
  verifyMappings(
    certificate,
    removedContract,
    survivorContract,
    capturedSurvivor,
    root,
    state,
  );
  const ledger = verifyLedger(certificate, root, state);
  verifyPerf(certificate, root, ledger.count, state);
  verifyRunner(certificate, capturedManifest, ledger, state);
}

function readManifestFile(manifestPath: string): ContractManifest {
  let raw: string;
  try {
    raw = readFileSync(manifestPath, "utf8");
  } catch (error) {
    throw new Error(
      `manifest cannot be read: ${error instanceof Error ? error.message : String(error)}`,
    );
  }
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch (error) {
    throw new Error(
      `manifest is not valid JSON: ${error instanceof Error ? error.message : String(error)}`,
    );
  }
  return validateContractManifest(parsed as ContractManifest);
}

function findManifestFiles(root: string): string[] {
  const contractsRoot = resolve(root, "test", "contracts");
  const result: string[] = [];
  const visit = (directory: string): void => {
    for (const entry of readdirSync(directory, { withFileTypes: true })) {
      const path = resolve(directory, entry.name);
      if (entry.isDirectory()) {
        visit(path);
      } else if (entry.isFile() && entry.name.endsWith(".manifest.json")) {
        result.push(path);
      }
    }
  };
  visit(contractsRoot);
  return result.sort();
}

function findContractFiles(root: string): string[] {
  const contractsRoot = resolve(root, "test", "contracts");
  const result: string[] = [];
  const visit = (directory: string): void => {
    for (const entry of readdirSync(directory, { withFileTypes: true })) {
      const path = resolve(directory, entry.name);
      if (entry.isDirectory()) {
        visit(path);
      } else if (
        entry.isFile()
        && /\.test\.[cm]?[jt]sx?$/u.test(entry.name)
      ) {
        result.push(path);
      }
    }
  };
  visit(contractsRoot);
  return result.sort();
}

export function findReductionCertificates(root: string): string[] {
  const reductionsRoot = resolve(root, CANONICAL_REDUCTION_DIRECTORY);
  if (!existsSync(reductionsRoot)) {
    return [];
  }
  const result: string[] = [];
  const visit = (directory: string): void => {
    for (const entry of readdirSync(directory, { withFileTypes: true })) {
      const path = resolve(directory, entry.name);
      if (entry.isDirectory()) {
        visit(path);
      } else if (
        entry.isFile()
        && entry.name.endsWith(REDUCTION_CAPTURE_SUFFIX)
      ) {
        result.push(repositoryRelativePath(root, path));
      }
    }
  };
  visit(reductionsRoot);
  return result.sort();
}

function repositoryRelativePath(root: string, path: string): string {
  const relativePath = relative(root, resolve(root, path)).replaceAll("\\", "/");
  if (relativePath === ".." || relativePath.startsWith("../")) {
    throw new Error(`contract source must remain under the repository root: ${path}`);
  }
  return relativePath;
}

function readLaneTransitionJson(path: string, root: string, description: string): unknown {
  const relativePath = assertSafeRepoRelativePath(path, description);
  try {
    return JSON.parse(readFileSync(resolveRepositoryPath(relativePath, root), "utf8"));
  } catch (error) {
    return fail(
      "LANE_TRANSITION_VERIFY_INPUT",
      `${description} cannot be read as JSON: ${
        error instanceof Error ? error.message : String(error)
      }`,
    );
  }
}

function verifyLaneTransitionEvidence(
  evidence: LaneTransitionEvidence,
  root: string,
  description: string,
): ContractReductionCapture | undefined {
  let bytes: Buffer;
  try {
    bytes = readFileSync(resolveRepositoryPath(evidence.path, root));
  } catch (error) {
    return fail(
      "LANE_TRANSITION_VERIFY_EVIDENCE",
      `${description} ${evidence.path} cannot be read: ${
        error instanceof Error ? error.message : String(error)
      }`,
    );
  }
  if (evidence.role === "exact-prefix-capture") {
    let parsed: unknown;
    try {
      parsed = JSON.parse(bytes.toString("utf8"));
    } catch (error) {
      return fail(
        "LANE_TRANSITION_VERIFY_EVIDENCE",
        `${description} ${evidence.path} is not valid reduction JSON: ${
          error instanceof Error ? error.message : String(error)
        }`,
      );
    }
    const reduction = validateContractReduction(parsed);
    const expectedHash = hashContractReduction(reduction);
    if (
      reduction.proof.capture.sha256 !== expectedHash
      || evidence.sha256 !== expectedHash
    ) {
      return fail(
        "LANE_TRANSITION_VERIFY_EVIDENCE",
        `${description} semantic evidence hash does not match ${evidence.path}`,
      );
    }
    return reduction;
  }
  const expectedHash = createHash("sha256").update(bytes).digest("hex");
  if (evidence.sha256 !== expectedHash) {
    return fail(
      "LANE_TRANSITION_VERIFY_EVIDENCE",
      `${description} semantic evidence hash does not match ${evidence.path}`,
    );
  }
  return undefined;
}

function sameMembers(
  actual: readonly string[],
  expected: readonly string[],
): boolean {
  const left = [...actual].sort();
  const right = [...expected].sort();
  return left.length === right.length
    && left.every((value, index) => value === right[index]);
}

type RunnerRow = {
  file: string;
  gitSpawns: number;
  descendantGitSpawns: number;
  tests: number;
  gitCallCount: number;
};

type RunnerSnapshot = {
  parent: number;
  descendantSpawns: number;
  tests: number;
  files: string[];
  rows: RunnerRow[];
};

type LedgerRow = {
  file: string;
  spawns: number;
  tests: number;
};

type LedgerSnapshot = {
  attributedSpawns: number;
  tests: number;
  files: string[];
  rows: LedgerRow[];
};

function codeUnitCompare(left: string, right: string): number {
  return left < right ? -1 : left > right ? 1 : 0;
}

function runnerSnapshotFromEvidence(evidence: LaneRunnerEvidence): RunnerSnapshot {
  return {
    parent: evidence.totals.parent,
    descendantSpawns: evidence.totals.descendantSpawns,
    tests: evidence.totals.tests,
    files: evidence.files.map((file) => file.file).sort(codeUnitCompare),
    rows: evidence.files.map((file) => ({
      file: file.file,
      gitSpawns: file.gitSpawns,
      descendantGitSpawns: file.descendantGitSpawns,
      tests: file.tests,
      gitCallCount: file.gitCallCount,
    })).sort((left, right) => codeUnitCompare(left.file, right.file)),
  };
}

function runnerSnapshotFromReduction(reduction: ContractReductionCapture): RunnerSnapshot {
  let report: unknown;
  try {
    report = JSON.parse(reduction.inputs.runnerReport.raw);
  } catch (error) {
    return fail(
      "LANE_TRANSITION_VERIFY_RUNNER_CHAIN",
      `genesis runner report is not valid JSON: ${error instanceof Error ? error.message : String(error)}`,
    );
  }
  const projected = projectLaneRunnerReport(report, "genesis runner report");
  const rows = projected.files;
  return {
    parent: projected.totals.parent,
    descendantSpawns: projected.totals.descendantSpawns,
    tests: projected.totals.tests,
    files: rows.map((row) => row.file),
    rows,
  };
}

function readRemovedLedgerSnapshot(
  evidence: LaneRemovedLedgerEvidence,
  root: string,
): LedgerSnapshot {
  const absolute = resolveRepositoryPath(evidence.path, root);
  let bytes: Buffer;
  try {
    bytes = readFileSync(absolute);
  } catch (error) {
    return fail(
      "LANE_TRANSITION_VERIFY_LEDGER",
      `${evidence.path} cannot be read: ${error instanceof Error ? error.message : String(error)}`,
    );
  }
  const actualHash = createHash("sha256").update(bytes).digest("hex");
  if (actualHash !== evidence.sha256 || bytes.length !== evidence.bytes) {
    return fail(
      "LANE_TRANSITION_VERIFY_LEDGER",
      "removedLedger sha256 and bytes must describe the original ledger file",
    );
  }
  let parsed: unknown;
  try {
    parsed = JSON.parse(bytes.toString("utf8"));
  } catch (error) {
    return fail(
      "LANE_TRANSITION_VERIFY_LEDGER",
      `${evidence.path} is not valid JSON: ${error instanceof Error ? error.message : String(error)}`,
    );
  }
  const ledger = record(
    parsed,
    "removed ledger",
    "LANE_TRANSITION_VERIFY_LEDGER",
  );
  const files = record(ledger.files, "removed ledger.files", "LANE_TRANSITION_VERIFY_LEDGER");
  const rows = Object.entries(files).map(([file, value]) => {
    const entry = record(value, `removed ledger.files.${file}`, "LANE_TRANSITION_VERIFY_LEDGER");
    return {
      file: assertSafeRepoRelativePath(file, `removed ledger.files.${file}`),
      spawns: numberField(entry.spawns, `removed ledger.files.${file}.spawns`),
      tests: numberField(entry.tests, `removed ledger.files.${file}.tests`),
    };
  }).sort((left, right) => codeUnitCompare(left.file, right.file));
  const sum = rows.reduce((total, row) => total + row.spawns, 0);
  const tests = rows.reduce((total, row) => total + row.tests, 0);
  const laneSpawns = numberField(ledger.laneSpawns, "removed ledger.laneSpawns");
  if (sum !== laneSpawns) {
    return fail(
      "LANE_TRANSITION_VERIFY_LEDGER",
      `removed ledger laneSpawns ${laneSpawns} does not equal entry sum ${sum}`,
    );
  }
  const removed = rows.find((row) => row.file === evidence.file);
  if (!removed) {
    return fail(
      "LANE_TRANSITION_VERIFY_LEDGER",
      `removed ledger.files.${evidence.file} is required`,
    );
  }
  if (removed.spawns !== evidence.spawns || removed.tests !== evidence.tests) {
    return fail(
      "LANE_TRANSITION_VERIFY_LEDGER",
      "removedLedger spawns and tests must match the original ledger row",
    );
  }
  return {
    attributedSpawns: sum,
    tests,
    files: rows.map((row) => row.file),
    rows,
  };
}

function verifyTransitionKindBindings(
  sidecar: LaneTransitionSidecar,
  reductions: readonly ContractReductionCapture[],
): void {
  const { kind, support, removedContract } = sidecar.transition;
  if (kind === "exact-prefix") {
    const reduction = reductions.find((item) =>
      item.proof.removedContractId === support.removedContractId
      && item.contract.source.file === support.removedFile
    );
    if (!reduction) {
      return fail(
        "LANE_TRANSITION_VERIFY_EVIDENCE",
        "exact-prefix evidence does not bind to transition support",
      );
    }
    if (sidecar.transition.lifecycleId !== reduction.proof.lifecycleId) {
      return fail(
        "LANE_TRANSITION_VERIFY_EVIDENCE",
        "exact-prefix transition lifecycleId must equal proof.lifecycleId",
      );
    }
    const { delta } = sidecar.transition;
    if (
      sidecar.transition.removedLedger.spawns !== -reduction.proof.ledger.delta
      ||       sidecar.transition.removedLedger.tests !== -reduction.proof.ledger.tests.delta
      || delta.attributedSpawns !== reduction.proof.ledger.delta
      || delta.measuredSpawns !== reduction.proof.perf.delta
      || delta.tests !== reduction.proof.ledger.tests.delta
      || delta.files !== reduction.proof.ledger.files.delta
    ) {
      return fail(
        "LANE_TRANSITION_VERIFY_EVIDENCE",
        "exact-prefix transition deltas must equal proof ledger, perf, test, and file deltas",
      );
    }
    return;
  }
  if (kind === "setup-trim") {
    if (removedContract) {
      return fail(
        "LANE_TRANSITION_VERIFY_SUPPORT",
        "setup-trim transition must not embed removedContract",
      );
    }
    if (sidecar.transition.delta.files !== 0 || sidecar.transition.delta.tests !== 0) {
      return fail(
        "LANE_TRANSITION_VERIFY_SUPPORT",
        "setup-trim transition must keep files and tests at delta 0",
      );
    }
    return;
  }
  if (!removedContract) {
    return fail(
      "LANE_TRANSITION_VERIFY_SUPPORT",
      "pal-relocation transition must embed removedContract",
    );
  }
  if (
    removedContract.id !== support.removedContractId
    || removedContract.source.file !== support.removedFile
  ) {
    return fail(
      "LANE_TRANSITION_VERIFY_SUPPORT",
      "pal-relocation removedContract does not bind to transition support",
    );
  }
}

function verifyLaneTransitionRunner(sidecar: LaneTransitionSidecar, root: string): void {
  const { removedFile } = sidecar.transition.support;
  const { kind } = sidecar.transition;
  readRemovedLedgerSnapshot(sidecar.transition.removedLedger, root);
  const pre = summarizeRunnerCapture(sidecar.transition.preRunner);
  const post = summarizeRunnerCapture(sidecar.transition.postRunner);
  if (pre.unrecorded !== 0 || post.unrecorded !== 0) {
    return fail(
      "LANE_TRANSITION_VERIFY_RUNNER",
      "embedded runner evidence must not contain unrecorded git spawns",
    );
  }
  if (pre.files.filter((file) => file === removedFile).length !== 1) {
    return fail(
      "LANE_TRANSITION_VERIFY_RUNNER",
      `pre runner evidence must include removed file ${removedFile}`,
    );
  }
  if (kind === "setup-trim") {
    if (!post.files.includes(removedFile)) {
      return fail(
        "LANE_TRANSITION_VERIFY_RUNNER",
        `setup-trim post runner evidence must keep subject file ${removedFile}`,
      );
    }
  } else if (post.files.includes(removedFile)) {
    return fail(
      "LANE_TRANSITION_VERIFY_RUNNER",
      `post runner evidence must omit removed file ${removedFile}`,
    );
  }
  const expected: LaneTransitionTotals = {
    ...deriveLaneTransitionDelta(
      sidecar.transition.preRunner,
      sidecar.transition.postRunner,
      removedFile,
      sidecar.transition.removedLedger,
      kind,
    ),
  };
  if (!sameJson(expected, sidecar.transition.delta)) {
    return fail(
      "LANE_TRANSITION_VERIFY_RUNNER",
      "embedded runner evidence does not reconcile to transition.delta, including attributedSpawns",
    );
  }
}

export function verifyLaneTransitionSidecar(
  transitionPath: string,
  root = realpathSync(process.cwd()),
): LaneTransitionSidecar {
  const relativePath = assertSafeRepoRelativePath(
    transitionPath,
    "lane transition path",
  );
  const sidecar = validateLaneTransition(readLaneTransitionJson(
    relativePath,
    root,
    "lane transition sidecar",
  ));
  if (sidecar.transition.capture.path !== relativePath) {
    return fail(
      "LANE_TRANSITION_VERIFY_CAPTURE_PATH",
      `transition.capture.path must equal ${relativePath}`,
    );
  }
  const expectedHash = hashLaneTransition(sidecar);
  if (sidecar.transition.capture.sha256 !== expectedHash) {
    return fail(
      "LANE_TRANSITION_VERIFY_HASH",
      "transition.capture.sha256 does not match the canonical sidecar hash",
    );
  }
  const reductions = sidecar.transition.semanticEvidence.flatMap((evidence, index) => {
    const reduction = verifyLaneTransitionEvidence(
      evidence,
      root,
      `transition.semanticEvidence[${index}]`,
    );
    return reduction ? [reduction] : [];
  });
  verifyTransitionKindBindings(sidecar, reductions);
  verifyLaneTransitionRunner(sidecar, root);
  return sidecar;
}

function performanceBudgetTotals(
  value: unknown,
  description: string,
): {
  effectiveCeiling: number;
  raiseSum: number;
  laneFileCount: number;
  laneDescendantSpawns: number;
} {
  const budget = record(value, description, "LANE_TRANSITION_VERIFY_PERF");
  const contracts = record(
    budget.contracts,
    `${description}.contracts`,
    "LANE_TRANSITION_VERIFY_PERF",
  );
  const baseline = numberField(
    contracts.laneSpawnBaseline,
    `${description}.contracts.laneSpawnBaseline`,
  );
  if (!Array.isArray(contracts.ceilingRaises)) {
    return fail(
      "LANE_TRANSITION_VERIFY_PERF",
      `${description}.contracts.ceilingRaises must be an array`,
    );
  }
  const raiseSum = contracts.ceilingRaises.reduce((sum, value, index) => {
    const raise = record(
      value,
      `${description}.contracts.ceilingRaises[${index}]`,
      "LANE_TRANSITION_VERIFY_PERF",
    );
    return sum + numberField(
      raise.spawns,
      `${description}.contracts.ceilingRaises[${index}].spawns`,
    );
  }, 0);
  return {
    effectiveCeiling: baseline + raiseSum,
    raiseSum,
    laneFileCount: numberField(
      contracts.laneFileCount,
      `${description}.contracts.laneFileCount`,
    ),
    laneDescendantSpawns: numberField(
      contracts.laneDescendantSpawns,
      `${description}.contracts.laneDescendantSpawns`,
    ),
  };
}

function readLaneTransitionGenesis(root: string): LaneTransitionGenesis {
  const genesis = validateLaneTransitionGenesis(readLaneTransitionJson(
    LANE_TRANSITION_GENESIS_PATH,
    root,
    "lane transition genesis",
  ));
  const roles = genesis.genesis.evidence.map((evidence) => evidence.role);
  if (!sameMembers(roles, GENESIS_EVIDENCE_ROLES)) {
    return fail(
      "LANE_TRANSITION_VERIFY_GENESIS",
      `genesis evidence roles must be exactly ${GENESIS_EVIDENCE_ROLES.join(", ")}`,
    );
  }
  let reduction: ContractReductionCapture | undefined;
  for (const [index, evidence] of genesis.genesis.evidence.entries()) {
    const verified = verifyLaneTransitionEvidence(
      evidence,
      root,
      `genesis.evidence[${index}]`,
    );
    if (verified) {
      reduction = verified;
    }
  }
  if (!reduction) {
    return fail(
      "LANE_TRANSITION_VERIFY_GENESIS",
      "genesis evidence must reference an exact-prefix reduction capture",
    );
  }
  const perfEvidence = genesis.genesis.evidence.find(
    (evidence) => evidence.role === "perf-budget-snapshot",
  );
  if (!perfEvidence) {
    return fail(
      "LANE_TRANSITION_VERIFY_GENESIS",
      "genesis evidence must reference a perf-budget snapshot",
    );
  }
  const snapshot = performanceBudgetTotals(
    readLaneTransitionJson(perfEvidence.path, root, "genesis perf-budget snapshot"),
    "genesis perf-budget snapshot",
  );
  const expected: LaneTransitionTotals = {
    attributedSpawns: reduction.proof.ledger.expected,
    measuredSpawns: snapshot.effectiveCeiling,
    descendantSpawns: reduction.runner.descendant,
    tests: reduction.proof.ledger.tests.expected,
    files: reduction.proof.ledger.files.expected,
  };
  if (snapshot.laneDescendantSpawns !== reduction.runner.descendant) {
    return fail(
      "LANE_TRANSITION_VERIFY_GENESIS",
      "genesis perf snapshot descendant total does not match exact-prefix runner descendant total",
    );
  }
  if (snapshot.laneFileCount !== reduction.proof.ledger.files.expected) {
    return fail(
      "LANE_TRANSITION_VERIFY_GENESIS",
      "genesis perf snapshot laneFileCount does not match exact-prefix file total",
    );
  }
  if (reduction.proof.perf.expected !== snapshot.effectiveCeiling) {
    return fail(
      "LANE_TRANSITION_VERIFY_GENESIS",
      "genesis perf snapshot effective ceiling does not match exact-prefix perf expected",
    );
  }
  const actual: LaneTransitionTotals = {
    attributedSpawns: genesis.genesis.attributedSpawns,
    measuredSpawns: genesis.genesis.measuredSpawns,
    descendantSpawns: genesis.genesis.descendantSpawns,
    tests: genesis.genesis.tests,
    files: genesis.genesis.files,
  };
  if (!sameJson(actual, expected)) {
    return fail(
      "LANE_TRANSITION_VERIFY_GENESIS",
      `genesis totals ${JSON.stringify(actual)} do not match exact-prefix evidence ${
        JSON.stringify(expected)
      }`,
    );
  }
  if (genesis.genesis.raiseSum !== snapshot.raiseSum) {
    return fail(
      "LANE_TRANSITION_VERIFY_GENESIS",
      "genesis raiseSum does not match perf-budget snapshot",
    );
  }
  return genesis;
}

function findLaneTransitionSidecars(root: string): string[] {
  const transitionsRoot = resolve(root, CANONICAL_LANE_TRANSITION_DIRECTORY);
  if (!existsSync(transitionsRoot)) {
    return [];
  }
  const result: string[] = [];
  const visit = (directory: string): void => {
    for (const entry of readdirSync(directory, { withFileTypes: true })) {
      const path = resolve(directory, entry.name);
      if (entry.isDirectory()) {
        visit(path);
      } else if (entry.isFile() && entry.name.endsWith(LANE_TRANSITION_SUFFIX)) {
        result.push(repositoryRelativePath(root, path));
      }
    }
  };
  visit(transitionsRoot);
  return result.sort();
}

function findLaneCheckpointSidecars(root: string): string[] {
  const transitionsRoot = resolve(root, CANONICAL_LANE_TRANSITION_DIRECTORY);
  if (!existsSync(transitionsRoot)) {
    return [];
  }
  const result: string[] = [];
  const visit = (directory: string): void => {
    for (const entry of readdirSync(directory, { withFileTypes: true })) {
      const path = resolve(directory, entry.name);
      if (entry.isDirectory()) {
        visit(path);
      } else if (entry.isFile() && entry.name.endsWith(LANE_CHECKPOINT_SUFFIX)) {
        result.push(repositoryRelativePath(root, path));
      }
    }
  };
  visit(transitionsRoot);
  return result.sort();
}

function verifyLaneCheckpointSidecar(relativePath: string, root: string): LaneCheckpointSidecar {
  const absolute = resolveRepositoryPath(relativePath, root);
  const sidecar = validateLaneCheckpoint(JSON.parse(readFileSync(absolute, "utf8")));
  if (sidecar.checkpoint.capture.path !== relativePath.replace(/\\/gu, "/")) {
    return fail(
      "LANE_CHECKPOINT_VERIFY_CAPTURE_PATH",
      `checkpoint capture path ${sidecar.checkpoint.capture.path} does not match ${relativePath}`,
    );
  }
  const expected = hashLaneCheckpoint(sidecar);
  if (sidecar.checkpoint.capture.sha256 !== expected) {
    return fail(
      "LANE_CHECKPOINT_VERIFY_HASH",
      `checkpoint.capture.sha256 ${sidecar.checkpoint.capture.sha256} does not match ${expected}`,
    );
  }
  for (const predecessor of sidecar.checkpoint.predecessors) {
    const predecessorAbsolute = resolveRepositoryPath(predecessor.path, root);
    if (!existsSync(predecessorAbsolute)) {
      return fail(
        "LANE_CHECKPOINT_VERIFY_PREDECESSOR",
        `predecessor path missing: ${predecessor.path}`,
      );
    }
    if (predecessor.kind === "lane-transition") {
      const prior = validateLaneTransition(JSON.parse(readFileSync(predecessorAbsolute, "utf8")));
      if (prior.transition.lifecycleId !== predecessor.lifecycleId) {
        return fail(
          "LANE_CHECKPOINT_VERIFY_PREDECESSOR",
          `predecessor lifecycleId ${predecessor.lifecycleId} does not match ${prior.transition.lifecycleId}`,
        );
      }
      if (prior.transition.capture.sha256 !== predecessor.sha256) {
        return fail(
          "LANE_CHECKPOINT_VERIFY_PREDECESSOR",
          `predecessor ${predecessor.path} capture sha256 mismatch`,
        );
      }
    } else {
      const bytes = readFileSync(predecessorAbsolute);
      const digest = createHash("sha256").update(bytes).digest("hex");
      if (digest !== predecessor.sha256) {
        return fail(
          "LANE_CHECKPOINT_VERIFY_PREDECESSOR",
          `predecessor ${predecessor.path} sha256 mismatch`,
        );
      }
    }
  }
  if (sidecar.checkpoint.gapAttribution) {
    const gapAbsolute = resolveRepositoryPath(sidecar.checkpoint.gapAttribution.path, root);
    if (!existsSync(gapAbsolute)) {
      return fail(
        "LANE_CHECKPOINT_VERIFY_GAP",
        `gap attribution path missing: ${sidecar.checkpoint.gapAttribution.path}`,
      );
    }
    const digest = createHash("sha256").update(readFileSync(gapAbsolute)).digest("hex");
    if (digest !== sidecar.checkpoint.gapAttribution.sha256) {
      return fail(
        "LANE_CHECKPOINT_VERIFY_GAP",
        `gap attribution sha256 mismatch for ${sidecar.checkpoint.gapAttribution.path}`,
      );
    }
    const gap = JSON.parse(readFileSync(gapAbsolute, "utf8")) as {
      parentDelta?: number;
      fileDeltas?: Array<{ delta?: number }>;
      sumCheck?: { fileDeltaSum?: number; equalsParentDelta?: boolean };
    };
    if (!Array.isArray(gap.fileDeltas) || typeof gap.parentDelta !== "number") {
      return fail("LANE_CHECKPOINT_VERIFY_GAP", "gap attribution must declare parentDelta and fileDeltas");
    }
    const fileDeltaSum = gap.fileDeltas.reduce(
      (sum, row) => sum + (typeof row.delta === "number" ? row.delta : Number.NaN),
      0,
    );
    if (fileDeltaSum !== gap.parentDelta) {
      return fail(
        "LANE_CHECKPOINT_VERIFY_GAP",
        `gap fileDeltaSum ${fileDeltaSum} does not equal parentDelta ${gap.parentDelta}`,
      );
    }
    if (gap.sumCheck?.fileDeltaSum !== fileDeltaSum || gap.sumCheck.equalsParentDelta !== true) {
      return fail("LANE_CHECKPOINT_VERIFY_GAP", "gap sumCheck does not confirm fileDeltaSum");
    }
  }
  return sidecar;
}

function liveLaneLedgerTotals(root: string): Pick<
  LaneTransitionTotals,
  "attributedSpawns" | "tests" | "files"
> {
  const ledger = record(
    jsonFile("test/contracts/ledger.json", root, "contract ledger"),
    "contract ledger",
    "LANE_TRANSITION_VERIFY_LEDGER",
  );
  const files = record(ledger.files, "contract ledger.files", "LANE_TRANSITION_VERIFY_LEDGER");
  let attributedSpawns = 0;
  let tests = 0;
  let count = 0;
  for (const [file, value] of Object.entries(files)) {
    const entry = record(value, `contract ledger.files.${file}`, "LANE_TRANSITION_VERIFY_LEDGER");
    attributedSpawns += numberField(entry.spawns, `contract ledger.files.${file}.spawns`);
    tests += numberField(entry.tests, `contract ledger.files.${file}.tests`);
    count += 1;
  }
  const laneSpawns = numberField(ledger.laneSpawns, "contract ledger.laneSpawns");
  if (attributedSpawns !== laneSpawns) {
    return fail(
      "LANE_TRANSITION_VERIFY_LEDGER",
      `contract ledger laneSpawns ${laneSpawns} does not equal entry sum ${attributedSpawns}`,
    );
  }
  return { attributedSpawns, tests, files: count };
}

function liveLaneLedgerSnapshot(root: string): LedgerSnapshot {
  const ledger = record(
    jsonFile("test/contracts/ledger.json", root, "contract ledger"),
    "contract ledger",
    "LANE_TRANSITION_VERIFY_LEDGER",
  );
  const files = record(ledger.files, "contract ledger.files", "LANE_TRANSITION_VERIFY_LEDGER");
  const rows = Object.entries(files).map(([file, value]) => {
    const entry = record(value, `contract ledger.files.${file}`, "LANE_TRANSITION_VERIFY_LEDGER");
    return {
      file: assertSafeRepoRelativePath(file, `contract ledger.files.${file}`),
      spawns: numberField(entry.spawns, `contract ledger.files.${file}.spawns`),
      tests: numberField(entry.tests, `contract ledger.files.${file}.tests`),
    };
  }).sort((left, right) => codeUnitCompare(left.file, right.file));
  const attributedSpawns = rows.reduce((sum, row) => sum + row.spawns, 0);
  const tests = rows.reduce((sum, row) => sum + row.tests, 0);
  const laneSpawns = numberField(ledger.laneSpawns, "contract ledger.laneSpawns");
  if (attributedSpawns !== laneSpawns) {
    return fail(
      "LANE_TRANSITION_VERIFY_LEDGER",
      `contract ledger laneSpawns ${laneSpawns} does not equal entry sum ${attributedSpawns}`,
    );
  }
  return {
    attributedSpawns,
    tests,
    files: rows.map((row) => row.file),
    rows,
  };
}

function liveLaneMeasuredTotals(
  root: string,
  expectedFiles: number,
): {
  measuredSpawns: number;
  descendantSpawns: number;
  files: number;
  raiseSum: number;
} {
  const budget = performanceBudgetTotals(
    jsonFile("test/perf-budgets.json", root, "performance budget"),
    "performance budget",
  );
  if (budget.laneFileCount !== expectedFiles) {
    return fail(
      "LANE_TRANSITION_VERIFY_PERF",
      "performance laneFileCount does not equal the live ledger file count",
    );
  }
  return {
    measuredSpawns: budget.effectiveCeiling,
    descendantSpawns: budget.laneDescendantSpawns,
    files: budget.laneFileCount,
    raiseSum: budget.raiseSum,
  };
}

function verifyLaneTransitionSupportAbsent(
  root: string,
  sidecars: readonly LaneTransitionSidecar[],
  genesisFiles: readonly string[],
): void {
  const ledger = record(
    jsonFile("test/contracts/ledger.json", root, "contract ledger"),
    "contract ledger",
    "LANE_TRANSITION_VERIFY_LEDGER",
  );
  const files = record(ledger.files, "contract ledger.files", "LANE_TRANSITION_VERIFY_LEDGER");
  const liveFiles = new Set(Object.keys(files));
  const genesisFileSet = new Set(genesisFiles);
  for (const liveFile of liveFiles) {
    if (!genesisFileSet.has(liveFile)) {
      return fail(
        "LANE_TRANSITION_VERIFY_SUPPORT",
        `live contract file ${liveFile} is not present in genesis runner evidence; lane-transition/v1 is exit-only`,
      );
    }
  }
  const supportByFile = new Map<string, LaneTransitionSidecar[]>();
  for (const sidecar of sidecars) {
    const { removedFile, removedContractId } = sidecar.transition.support;
    if (!genesisFileSet.has(removedFile)) {
      return fail(
        "LANE_TRANSITION_VERIFY_SUPPORT",
        `removed file ${removedFile} is not present in genesis runner evidence`,
      );
    }
    const owners = supportByFile.get(removedFile) ?? [];
    owners.push(sidecar);
    supportByFile.set(removedFile, owners);
    if (sidecar.transition.kind === "setup-trim") {
      if (!(removedFile in files)) {
        return fail(
          "LANE_TRANSITION_VERIFY_SUPPORT",
          `setup-trim subject ${removedFile} must remain in the live ledger`,
        );
      }
    } else if (removedFile in files) {
      return fail(
        "LANE_TRANSITION_VERIFY_SUPPORT",
        `removed file ${removedFile} is present in the live ledger`,
      );
    }
    if (sidecar.transition.kind !== "setup-trim") {
      for (const manifestPath of findManifestFiles(root)) {
        const manifest = readManifestFile(manifestPath);
        if (manifest.contracts.some((contract) => contract.id === removedContractId)) {
          return fail(
            "LANE_TRANSITION_VERIFY_SUPPORT",
            `removed contract ${removedContractId} is present in live manifests`,
          );
        }
      }
    }
  }
  for (const file of genesisFiles) {
    if (liveFiles.has(file)) {
      continue;
    }
    const owners = supportByFile.get(file) ?? [];
    if (owners.length !== 1) {
      return fail(
        "LANE_TRANSITION_VERIFY_SUPPORT",
        `absent genesis file ${file} must have exactly one transition support owner`,
      );
    }
  }
}

function removeRunnerFile(
  snapshot: RunnerSnapshot,
  removedFile: string,
): RunnerSnapshot {
  const rows = snapshot.rows.filter((row) => row.file !== removedFile);
  return {
    parent: rows.reduce((sum, row) => sum + row.gitSpawns, 0),
    descendantSpawns: rows.reduce((sum, row) => sum + row.descendantGitSpawns, 0),
    tests: rows.reduce((sum, row) => sum + row.tests, 0),
    files: rows.map((row) => row.file),
    rows,
  };
}

function removeLedgerFile(
  snapshot: LedgerSnapshot,
  removedFile: string,
): LedgerSnapshot {
  const rows = snapshot.rows.filter((row) => row.file !== removedFile);
  return {
    attributedSpawns: rows.reduce((sum, row) => sum + row.spawns, 0),
    tests: rows.reduce((sum, row) => sum + row.tests, 0),
    files: rows.map((row) => row.file),
    rows,
  };
}

function trimRunnerFile(
  snapshot: RunnerSnapshot,
  trimmedFile: string,
  nextSpawns: number,
  nextCallCount: number,
): RunnerSnapshot {
  const rows = snapshot.rows.map((row) => {
    if (row.file !== trimmedFile) {
      return row;
    }
    return {
      ...row,
      gitSpawns: nextSpawns,
      gitCallCount: nextCallCount,
    };
  });
  if (!rows.some((row) => row.file === trimmedFile)) {
    return fail(
      "LANE_TRANSITION_VERIFY_RUNNER_CHAIN",
      `setup-trim target ${trimmedFile} missing from runner chain state`,
    );
  }
  return {
    parent: rows.reduce((sum, row) => sum + row.gitSpawns, 0),
    descendantSpawns: rows.reduce((sum, row) => sum + row.descendantGitSpawns, 0),
    tests: rows.reduce((sum, row) => sum + row.tests, 0),
    files: rows.map((row) => row.file),
    rows,
  };
}

function trimLedgerFile(
  snapshot: LedgerSnapshot,
  trimmedFile: string,
  nextSpawns: number,
): LedgerSnapshot {
  const rows = snapshot.rows.map((row) => {
    if (row.file !== trimmedFile) {
      return row;
    }
    return {
      ...row,
      spawns: nextSpawns,
    };
  });
  if (!rows.some((row) => row.file === trimmedFile)) {
    return fail(
      "LANE_TRANSITION_VERIFY_LEDGER_CHAIN",
      `setup-trim target ${trimmedFile} missing from ledger chain state`,
    );
  }
  return {
    attributedSpawns: rows.reduce((sum, row) => sum + row.spawns, 0),
    tests: rows.reduce((sum, row) => sum + row.tests, 0),
    files: rows.map((row) => row.file),
    rows,
  };
}

function assertRunnerSnapshot(
  actual: RunnerSnapshot,
  expected: RunnerSnapshot,
  lifecycleId: string,
): void {
  if (!sameJson(actual, expected)) {
    return fail(
      "LANE_TRANSITION_VERIFY_RUNNER_CHAIN",
      `transition ${lifecycleId} preRunner does not match the expected chain state`,
    );
  }
}

function assertLedgerSnapshot(
  actual: LedgerSnapshot,
  expected: LedgerSnapshot,
  lifecycleId: string,
): void {
  if (!sameJson(actual, expected)) {
    return fail(
      "LANE_TRANSITION_VERIFY_LEDGER_CHAIN",
      `transition ${lifecycleId} removedLedger does not match the expected chain state`,
    );
  }
}

function verifyLaneTransitionChain(
  root: string,
  genesis: LaneTransitionGenesis,
  genesisReduction: ContractReductionCapture,
  sidecars: readonly LaneTransitionSidecar[],
  checkpoints: readonly LaneCheckpointSidecar[],
): LedgerSnapshot | undefined {
  // Setup-trim keeps file count fixed, so order by files then parent spawns.
  const sorted = [...sidecars].sort((left, right) => {
    const fileDelta =
      right.transition.preRunner.totals.files - left.transition.preRunner.totals.files;
    if (fileDelta !== 0) {
      return fileDelta;
    }
    return right.transition.preRunner.totals.parent - left.transition.preRunner.totals.parent;
  });
  for (let index = 1; index < sorted.length; index += 1) {
    const prev = sorted[index - 1].transition.preRunner.totals;
    const next = sorted[index].transition.preRunner.totals;
    if (prev.files === next.files && prev.parent === next.parent) {
      return fail(
        "LANE_TRANSITION_VERIFY_CHAIN",
        "transition preRunner file counts are ambiguous",
      );
    }
  }
  let runnerState = runnerSnapshotFromReduction(genesisReduction);
  if (
    runnerState.parent !== genesis.genesis.measuredSpawns
    || runnerState.descendantSpawns !== genesis.genesis.descendantSpawns
    || runnerState.tests !== genesis.genesis.tests
    || runnerState.files.length !== genesis.genesis.files
  ) {
    return fail(
      "LANE_TRANSITION_VERIFY_RUNNER_CHAIN",
      "genesis runner report does not match genesis totals",
    );
  }
  let ledgerState: LedgerSnapshot | undefined;
  const usedCheckpoints = new Set<string>();
  const appliedTransitionIds = new Set<string>();
  for (const sidecar of sorted) {
    const { lifecycleId, support, removedLedger, preRunner, postRunner } = sidecar.transition;
    const preRunnerState = runnerSnapshotFromEvidence(preRunner);
    if (!sameJson(preRunnerState, runnerState)) {
      const bridge = selectLaneCheckpointBridge(
        checkpoints,
        usedCheckpoints,
        preRunner.totals as {
          parent: number;
          descendantSpawns: number;
          tests: number;
          files: number;
          unrecorded: number;
        },
        appliedTransitionIds,
      );
      if (!bridge) {
        return fail(
          "LANE_TRANSITION_VERIFY_RUNNER_CHAIN",
          `transition ${lifecycleId} preRunner does not match the expected chain state`,
        );
      }
      usedCheckpoints.add(bridge.checkpoint.lifecycleId);
      // Checkpoint authorizes residual spawn drift on the retained file set without rewriting history.
      if (!sameJson(preRunnerState.files, runnerState.files)) {
        return fail(
          "LANE_CHECKPOINT_VERIFY_CHAIN",
          `checkpoint ${bridge.checkpoint.lifecycleId} cannot change the retained runner file set`,
        );
      }
      if (
        preRunnerState.parent !== bridge.checkpoint.frontier.measuredSpawns
        || preRunnerState.descendantSpawns !== bridge.checkpoint.frontier.descendantSpawns
        || preRunnerState.tests !== bridge.checkpoint.frontier.tests
        || preRunnerState.files.length !== bridge.checkpoint.frontier.files
      ) {
        return fail(
          "LANE_CHECKPOINT_VERIFY_CHAIN",
          `checkpoint ${bridge.checkpoint.lifecycleId} frontier does not match transition ${lifecycleId} preRunner`,
        );
      }
      runnerState = preRunnerState;
    } else {
      assertRunnerSnapshot(preRunnerState, runnerState, lifecycleId);
    }
    const ledgerPreState = readRemovedLedgerSnapshot(removedLedger, root);
    if (!ledgerState) {
      const genesisLedgerState: LedgerSnapshot = {
        attributedSpawns: genesis.genesis.attributedSpawns,
        tests: genesis.genesis.tests,
        files: runnerState.files,
        rows: ledgerPreState.rows,
      };
      if (
        ledgerPreState.attributedSpawns !== genesisLedgerState.attributedSpawns
        || ledgerPreState.tests !== genesisLedgerState.tests
        || !sameJson(ledgerPreState.files, genesisLedgerState.files)
      ) {
        return fail(
          "LANE_TRANSITION_VERIFY_LEDGER_CHAIN",
          `transition ${lifecycleId} removedLedger does not match genesis ledger state`,
        );
      }
      ledgerState = ledgerPreState;
    } else if (!sameJson(ledgerPreState.files, ledgerState.files)) {
      // File-set ledger chain stays strict; residual spawn edits on retained files are runner-only.
      assertLedgerSnapshot(ledgerPreState, ledgerState, lifecycleId);
    } else {
      ledgerState = ledgerPreState;
    }
    if (!sameJson(ledgerPreState.files, runnerState.files)) {
      return fail(
        "LANE_TRANSITION_VERIFY_CHAIN",
        `transition ${lifecycleId} runner and ledger file sets differ`,
      );
    }
    if (sidecar.transition.kind === "setup-trim") {
      const postSubject = postRunner.files.find((file) => file.file === support.removedFile);
      if (!postSubject) {
        return fail(
          "LANE_TRANSITION_VERIFY_RUNNER_CHAIN",
          `setup-trim transition ${lifecycleId} postRunner lacks ${support.removedFile}`,
        );
      }
      runnerState = trimRunnerFile(
        runnerState,
        support.removedFile,
        postSubject.gitSpawns,
        postSubject.gitCallCount,
      );
      ledgerState = trimLedgerFile(ledgerPreState, support.removedFile, postSubject.gitSpawns);
    } else {
      runnerState = removeRunnerFile(runnerState, support.removedFile);
      ledgerState = removeLedgerFile(ledgerPreState, support.removedFile);
    }
    const postRunnerState = runnerSnapshotFromEvidence(postRunner);
    if (!sameJson(postRunnerState, runnerState)) {
      return fail(
        "LANE_TRANSITION_VERIFY_RUNNER_CHAIN",
        `transition ${lifecycleId} postRunner does not match the applied chain state`,
      );
    }
    appliedTransitionIds.add(lifecycleId);
  }
  if (usedCheckpoints.size !== checkpoints.length) {
    return fail(
      "LANE_CHECKPOINT_UNUSED",
      "every lane-checkpoint must bridge exactly one transition discontinuity",
    );
  }
  return ledgerState;
}

export function verifyLaneTransitionSet(root = realpathSync(process.cwd())): void {
  const hasGenesis = existsSync(resolveRepositoryPath(LANE_TRANSITION_GENESIS_PATH, root));
  if (!hasGenesis) {
    const hasLedger = existsSync(resolveRepositoryPath("test/contracts/ledger.json", root));
    const hasPerf = existsSync(resolveRepositoryPath("test/perf-budgets.json", root));
    if (hasLedger && hasPerf) {
      return fail(
        "LANE_TRANSITION_VERIFY_GENESIS",
        "canonical lane transition genesis is required when live ledger and perf budget exist",
      );
    }
    return;
  }
  const genesis = readLaneTransitionGenesis(root);
  const genesisReduction = genesis.genesis.evidence
    .map((evidence, index) =>
      verifyLaneTransitionEvidence(evidence, root, `genesis.evidence[${index}]`)
    )
    .find((reduction): reduction is ContractReductionCapture => reduction !== undefined);
  if (!genesisReduction) {
    return fail(
      "LANE_TRANSITION_VERIFY_GENESIS",
      "genesis exact-prefix evidence is required for file ownership",
    );
  }
  const sidecars = findLaneTransitionSidecars(root).map((path) =>
    verifyLaneTransitionSidecar(path, root)
  );
  const checkpoints = findLaneCheckpointSidecars(root).map((path) =>
    verifyLaneCheckpointSidecar(path, root)
  );
  const terminalLedger = verifyLaneTransitionChain(
    root,
    genesis,
    genesisReduction,
    sidecars,
    checkpoints,
  );
  verifyLaneTransitionSupportAbsent(root, sidecars, genesisReduction.runner.files);
  const folded = foldLaneTransitions(genesis, sidecars, checkpoints);
  const ledger = liveLaneLedgerTotals(root);
  if (terminalLedger && !sameJson(terminalLedger, liveLaneLedgerSnapshot(root))) {
    return fail(
      "LANE_TRANSITION_VERIFY_LEDGER_CHAIN",
      "terminal transition ledger rows do not match the live ledger rows",
    );
  }
  const measured = liveLaneMeasuredTotals(root, ledger.files);
  const expected: LaneTransitionTotals = folded;
  const live: LaneTransitionTotals = {
    attributedSpawns: ledger.attributedSpawns,
    measuredSpawns: measured.measuredSpawns,
    descendantSpawns: measured.descendantSpawns,
    tests: ledger.tests,
    files: ledger.files,
  };
  if (!sameJson(expected, live)) {
    return fail(
      "LANE_TRANSITION_VERIFY_FOLD",
      `lane transition fold ${JSON.stringify(expected)} does not match live totals ${
        JSON.stringify(live)
      }`,
    );
  }
}

function verifyContractFileCoverage(
  root: string,
  manifests: readonly ContractManifest[],
): void {
  const covered = new Map<string, number>();
  for (const manifest of manifests) {
    for (const contract of manifest.contracts) {
      const path = repositoryRelativePath(root, contract.source.file);
      if (!existsSync(resolve(root, path))) {
        throw new Error(`missing contract file: ${path}`);
      }
      covered.set(path, (covered.get(path) ?? 0) + 1);
    }
  }

  const contractFiles = findContractFiles(root).map((path) =>
    repositoryRelativePath(root, path),
  );
  for (const path of contractFiles) {
    if (!covered.has(path)) {
      throw new Error(`missing contract-file coverage: ${path}`);
    }
  }
  for (const [path, count] of covered) {
    if (count !== 1) {
      throw new Error(`contract-file coverage is not one-to-one: ${path}`);
    }
  }
}

function main(args: readonly string[]): void {
  try {
    if (args.length === 2 && args[0] === "--manifest") {
      readManifestFile(resolve(process.cwd(), args[1]));
      return;
    }
    if (args.length === 2 && args[0] === "--reduction") {
      verifyContractReduction(args[1], realpathSync(process.cwd()));
      return;
    }
    if (args.length === 2 && args[0] === "--lane-transition") {
      verifyLaneTransitionSidecar(args[1], realpathSync(process.cwd()));
      return;
    }
    if (
      (args.length === 1 && args[0] === "--all")
      || (args.length === 2 && args[0] === "--all" && args[1] === "--require-contract-files")
    ) {
      const root = realpathSync(process.cwd());
      const manifests = findManifestFiles(root).map((path) =>
        readManifestFile(path),
      );
      if (args.length === 2) {
        verifyContractFileCoverage(root, manifests);
      }
      const reductionPaths = findReductionCertificates(root);
      const reductions = reductionPaths.map((path) =>
        readCertificate(path, root),
      );
      const frontier = new Set(reductionVerificationFrontier(
        reductions.map((reduction) => reduction.proof),
      ));
      const semanticHistory = new Set(reductionSemanticHistory(
        reductions.map((reduction) => reduction.proof),
      ));
      for (let index = 0; index < reductionPaths.length; index += 1) {
        if (frontier.has(reductions[index].proof.lifecycleId)) {
          verifyContractReduction(reductionPaths[index], root);
        } else if (semanticHistory.has(reductions[index].proof.lifecycleId)) {
          verifyRetainedReductionSemantics(reductionPaths[index], root);
        }
      }
      verifyLaneTransitionSet(root);
      return;
    }
    throw new Error(
      "usage: verify-contract-obligations.ts --manifest <path> | --reduction <path> | --lane-transition <path> | --all [--require-contract-files]",
    );
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    process.exitCode = 1;
  }
}

const invokedPath = process.argv[1];
if (
  invokedPath !== undefined
  && resolve(invokedPath) === fileURLToPath(import.meta.url)
) {
  main(process.argv.slice(2));
}
