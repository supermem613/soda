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

const CANONICAL_REDUCTION_DIRECTORY = "test/contracts/dsl/reductions";
const REDUCTION_CAPTURE_SUFFIX = ".capture.json";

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
  if (sum !== expectedSpawns) {
    return fail(
      "REDUCTION_VERIFY_LEDGER",
      `current ledger sum does not equal proof.ledger.${state === "pre" ? "expected" : "post"}`,
    );
  }
  if (tests !== expectedTests || count !== expectedFiles) {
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
  if (ceiling !== expectedCeiling) {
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
  if (state === "post" && ledger) {
    const expectedPostFiles = certificate.runner.files.filter(
      (file) => file !== certificate.contract.source.file,
    );
    if (!sameJson(expectedPostFiles, ledger.files)) {
      return fail(
        "REDUCTION_VERIFY_RUNNER",
        "live post-reduction ledger files do not equal the captured lane minus the removed contract",
      );
    }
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
      return;
    }
    throw new Error(
      "usage: verify-contract-obligations.ts --manifest <path> | --reduction <path> | --all [--require-contract-files]",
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
