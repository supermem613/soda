import { createHash } from "node:crypto";
import { existsSync, readdirSync, readFileSync } from "node:fs";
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
import {
  hashContractReduction,
  validateContractReduction,
  validateExactPrefixProof,
  validateNormalizedPilotReport,
  type ContractReductionCapture,
  type ExactPrefixClaim,
} from "../test/contracts/dsl/reduction.js";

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
  currentManifest: ContractManifest,
  root: string,
): void {
  const removed = currentManifest.contracts.find(
    (contract) => contract.id === certificate.proof.removedContractId,
  )!;
  const survivor = currentManifest.contracts.find(
    (contract) => contract.id === certificate.proof.survivorContractId,
  )!;

  const expectedAfterIds = currentManifest.contracts
    .map((contract) => contract.id)
    .filter((id) => id !== removed.id);
  if (!sameJson(certificate.proof.afterIds, expectedAfterIds)) {
    return fail(
      "REDUCTION_VERIFY_AFTER_IDS",
      "proof.afterIds does not describe the current post-reduction contract set",
    );
  }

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

  for (const step of [...removed.steps, ...survivor.steps]) {
    verifySourceAnchor(step, root);
  }

  for (const mapping of certificate.proof.stepMappings) {
    const removedStep = removed.steps.find((step) => step.id === mapping.removed);
    const survivorStep = survivor.steps.find((step) => step.id === mapping.survivor);
    const exempt = aliases.get(mappingKey(mapping.removed, mapping.survivor))
      ?? new Set<SemanticField>();
    for (const field of SEMANTIC_FIELDS) {
      if (!sameJson(stepField(removedStep!, field), stepField(survivorStep!, field)) && !exempt.has(field)) {
        return fail(
          semanticFailureCode(field),
          `${field} differs for ${mapping.removed} -> ${mapping.survivor}`,
        );
      }
    }
  }

  for (const exact of certificate.proof.exactMappings) {
    const removedStep = removed.steps.find((step) => step.id === exact.removed)!;
    const survivorStep = survivor.steps.find((step) => step.id === exact.survivor)!;
    if (SEMANTIC_FIELDS.some((field) => !sameJson(
      stepField(removedStep, field),
      stepField(survivorStep, field),
    ))) {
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
  if (sum !== certificate.proof.ledger.expected) {
    return fail(
      "REDUCTION_VERIFY_LEDGER",
      "current ledger sum does not equal proof.ledger.expected",
    );
  }
  if (
    spawnsByFile.get(certificate.contract.source.file)
      !== certificate.proof.removedPrefix.length
  ) {
    return fail(
      "REDUCTION_VERIFY_LEDGER",
      "removed contract ledger cost does not equal the complete removed prefix",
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
  if (ceiling !== certificate.proof.perf.expected) {
    return fail(
      "REDUCTION_VERIFY_PERF",
      "live performance ceiling does not equal proof.perf.expected",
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
  currentManifest: ContractManifest,
  ledger: { tests: number; files: string[] },
): void {
  if (certificate.runner.unrecorded !== 0) {
    return fail(
      "REDUCTION_VERIFY_RUNNER",
      "captured runner report contains unrecorded git spawns",
    );
  }
  const allFiles = currentManifest.contracts.map((contract) => contract.source.file);
  if (certificate.runner.tests !== ledger.tests) {
    return fail(
      "REDUCTION_VERIFY_RUNNER",
      "captured runner test count does not equal the live ledger test sum",
    );
  }
  if (!sameJson([...certificate.runner.files].sort(), ledger.files)) {
    return fail(
      "REDUCTION_VERIFY_RUNNER",
      "captured runner files do not equal the live ledger file set",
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
    const contract = currentManifest.contracts.find((item) => item.id === id);
    if (!contract) {
      return fail("REDUCTION_VERIFY_RUNNER", `afterIds refers to missing contract ${id}`);
    }
    return contract.source.file;
  });
  const removedFile = currentManifest.contracts.find(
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

export function verifyContractReduction(
  certificatePath: string,
  root: string,
): void {
  const certificate = readCertificate(certificatePath, root);
  const manifestBytes = verifyInput(
    certificate.inputs.manifest,
    root,
    "manifest input",
  );
  const removedBaselineBytes = verifyInput(
    certificate.inputs.removedBaseline,
    root,
    "removed baseline input",
  );
  const survivorBaselineBytes = verifyInput(
    certificate.inputs.survivorBaseline,
    root,
    "survivor baseline input",
  );
  verifyInput(certificate.inputs.runnerReport, root, "runner report input");

  const currentManifest = JSON.parse(manifestBytes.toString("utf8")) as ContractManifest;
  let removedBaseline;
  let survivorBaseline;
  try {
    removedBaseline = validateNormalizedPilotReport(
      JSON.parse(removedBaselineBytes.toString("utf8")),
      "live removed baseline",
    );
    survivorBaseline = validateNormalizedPilotReport(
      JSON.parse(survivorBaselineBytes.toString("utf8")),
      "live survivor baseline",
    );
  } catch (error) {
    return fail(
      "REDUCTION_VERIFY_BASELINE",
      `live baseline is invalid: ${error instanceof Error ? error.message : String(error)}`,
    );
  }
  if (!sameJson(removedBaseline, certificate.baselines.removed)) {
    return fail(
      "REDUCTION_VERIFY_BASELINE",
      "live removed baseline differs from its captured normalized report",
    );
  }
  if (!sameJson(survivorBaseline, certificate.baselines.survivor)) {
    return fail(
      "REDUCTION_VERIFY_BASELINE",
      "live survivor baseline differs from its captured normalized report",
    );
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

  verifyMappings(certificate, currentManifest, root);
  const ledger = verifyLedger(certificate, root);
  verifyPerf(certificate, root, ledger.count);
  verifyRunner(certificate, currentManifest, ledger);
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
    if (
      (args.length === 1 && args[0] === "--all")
      || (args.length === 2 && args[0] === "--all" && args[1] === "--require-contract-files")
    ) {
      const manifests = findManifestFiles(process.cwd()).map((path) =>
        readManifestFile(path),
      );
      if (args.length === 2) {
        verifyContractFileCoverage(process.cwd(), manifests);
      }
      return;
    }
    throw new Error(
      "usage: verify-contract-obligations.ts --manifest <path> | --all [--require-contract-files]",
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
