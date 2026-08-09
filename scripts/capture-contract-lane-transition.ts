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
import { fileURLToPath } from "node:url";
import {
  assertSafeRepoRelativePath,
  getRepositoryRoot,
  resolveRepositoryPath,
} from "../test/support/repoRoot.js";
import {
  hashContractReduction,
  validateContractReduction,
} from "../test/contracts/dsl/reduction.js";
import {
  validateContractManifest,
  type ContractManifest,
  type ContractManifestContract,
} from "../test/contracts/dsl/manifest.js";
import {
  LANE_TRANSITION_TYPE,
  assertLaneTransitionEvidencePaths,
  deriveLaneTransitionDelta,
  hashLaneTransition,
  projectLaneRunnerReport,
  removedRunnerFile,
  summarizeRunnerCapture,
  validateLaneTransition,
  type LaneRunnerEvidence,
  type LaneRemovedLedgerEvidence,
  type LaneTransitionEvidence,
  type LaneTransitionKind,
  type LaneTransitionSidecar,
} from "../test/contracts/dsl/laneTransition.js";
import type { CaptureInput, ContractReductionCapture } from "../test/contracts/dsl/reduction.js";

const OUTPUT_DIRECTORY = "test/contracts/dsl/lane-transitions";
const OUTPUT_SUFFIX = ".transition.json";

export interface CaptureContractLaneTransitionOptions {
  kind: LaneTransitionKind;
  preRunnerReport: string;
  postRunnerReport: string;
  preLedger: string;
  removedContractId: string;
  removedFile: string;
  removedManifest?: string;
  semanticEvidence: Array<{ role: string; path: string }>;
  output: string;
  lifecycleId: string;
  force?: boolean;
  root?: string;
}

export class CaptureLaneTransitionError extends Error {
  readonly code: string;

  constructor(code: string, message: string) {
    super(`${code}: ${message}`);
    this.name = "CaptureLaneTransitionError";
    this.code = code;
  }
}

function fail(code: string, message: string): never {
  throw new CaptureLaneTransitionError(code, message);
}

function text(value: unknown, description: string): string {
  if (typeof value !== "string" || value.length === 0) {
    return fail("CAPTURE_LANE_TRANSITION_INPUT", `${description} must be a non-empty string`);
  }
  return value;
}

function identifier(value: unknown, description: string): string {
  const result = text(value, description);
  if (!/^[A-Za-z0-9][A-Za-z0-9._:-]*$/u.test(result)) {
    return fail("CAPTURE_LANE_TRANSITION_INPUT", `${description} must be an identifier`);
  }
  return result;
}

function safePath(value: unknown, description: string): string {
  try {
    return assertSafeRepoRelativePath(value, description);
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    return fail(
      "CAPTURE_LANE_TRANSITION_PATH",
      message.startsWith("CAPTURE_PATH: ")
        ? message.slice("CAPTURE_PATH: ".length)
        : message,
    );
  }
}

function isInside(root: string, candidate: string): boolean {
  const relative = path.relative(root, candidate);
  return relative === "" || (
    !relative.startsWith("..") && !path.isAbsolute(relative)
  );
}

function outputPath(value: unknown, root: string): { relative: string; absolute: string } {
  const relative = safePath(value, "output path");
  if (!relative.startsWith(`${OUTPUT_DIRECTORY}/`) || !relative.endsWith(OUTPUT_SUFFIX)) {
    return fail(
      "CAPTURE_LANE_TRANSITION_PATH",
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
          "CAPTURE_LANE_TRANSITION_PATH",
          `output path escapes the repository through a symbolic link: ${relative}`,
        );
      }
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code === "ENOENT") {
        continue;
      }
      return fail(
        "CAPTURE_LANE_TRANSITION_PATH",
        `cannot inspect output path ${relative}: ${
          error instanceof Error ? error.message : String(error)
        }`,
      );
    }
  }
  return { relative, absolute };
}

function inputBytes(value: unknown, root: string, description: string): CaptureInput {
  const relative = safePath(value, description);
  let bytes: Buffer;
  try {
    bytes = readFileSync(resolveRepositoryPath(relative, root));
  } catch (error) {
    return fail(
      "CAPTURE_LANE_TRANSITION_INPUT",
      `${relative} cannot be read: ${error instanceof Error ? error.message : String(error)}`,
    );
  }
  return {
    path: relative,
    sha256: createHash("sha256").update(bytes).digest("hex"),
    bytes: bytes.length,
    raw: bytes.toString("utf8"),
  };
}

function projectRunnerEvidence(input: CaptureInput): LaneRunnerEvidence {
  let parsed: unknown;
  try {
    parsed = JSON.parse(input.raw);
  } catch (error) {
    return fail(
      "CAPTURE_LANE_TRANSITION_RUNNER",
      `${input.path} is not valid JSON: ${error instanceof Error ? error.message : String(error)}`,
    );
  }
  const report = typeof parsed === "object" && parsed !== null && !Array.isArray(parsed)
    ? parsed as Record<string, unknown>
    : fail("CAPTURE_LANE_TRANSITION_RUNNER", `${input.path} must be a runner report object`);
  const projection = projectLaneRunnerReport(report, input.path);
  return {
    original: {
      path: input.path,
      sha256: input.sha256,
      bytes: input.bytes,
    },
    totals: projection.totals,
    files: projection.files,
  };
}

function projectRemovedLedger(
  input: CaptureInput,
  removedFile: string,
): LaneRemovedLedgerEvidence {
  let parsed: unknown;
  try {
    parsed = JSON.parse(input.raw);
  } catch (error) {
    return fail(
      "CAPTURE_LANE_TRANSITION_LEDGER",
      `${input.path} is not valid JSON: ${error instanceof Error ? error.message : String(error)}`,
    );
  }
  const ledger = typeof parsed === "object" && parsed !== null && !Array.isArray(parsed)
    ? parsed as Record<string, unknown>
    : fail("CAPTURE_LANE_TRANSITION_LEDGER", `${input.path} must be a ledger object`);
  const files = typeof ledger.files === "object" && ledger.files !== null && !Array.isArray(ledger.files)
    ? ledger.files as Record<string, unknown>
    : fail("CAPTURE_LANE_TRANSITION_LEDGER", `${input.path}.files must be an object`);
  let sum = 0;
  for (const [file, value] of Object.entries(files)) {
    const entry = typeof value === "object" && value !== null && !Array.isArray(value)
      ? value as Record<string, unknown>
      : fail("CAPTURE_LANE_TRANSITION_LEDGER", `${input.path}.files.${file} must be an object`);
    const spawns = Number(entry.spawns);
    if (!Number.isSafeInteger(spawns) || spawns < 0) {
      return fail("CAPTURE_LANE_TRANSITION_LEDGER", `${input.path}.files.${file}.spawns must be >= 0`);
    }
    sum += spawns;
  }
  if (sum !== Number(ledger.laneSpawns)) {
    return fail(
      "CAPTURE_LANE_TRANSITION_LEDGER",
      `${input.path}.laneSpawns must equal the sum of file spawns`,
    );
  }
  const safeRemovedFile = safePath(removedFile, "removed file");
  const removed = files[safeRemovedFile];
  if (removed === undefined) {
    return fail(
      "CAPTURE_LANE_TRANSITION_LEDGER",
      `${input.path} must contain removed file ${safeRemovedFile}`,
    );
  }
  const entry = typeof removed === "object" && removed !== null && !Array.isArray(removed)
    ? removed as Record<string, unknown>
    : fail("CAPTURE_LANE_TRANSITION_LEDGER", `${input.path}.files.${safeRemovedFile} must be an object`);
  const spawns = Number(entry.spawns);
  const tests = Number(entry.tests);
  if (!Number.isSafeInteger(spawns) || spawns < 0) {
    return fail("CAPTURE_LANE_TRANSITION_LEDGER", `${input.path}.files.${safeRemovedFile}.spawns must be >= 0`);
  }
  if (!Number.isSafeInteger(tests) || tests < 0) {
    return fail("CAPTURE_LANE_TRANSITION_LEDGER", `${input.path}.files.${safeRemovedFile}.tests must be >= 0`);
  }
  return {
    path: input.path,
    sha256: input.sha256,
    bytes: input.bytes,
    file: safeRemovedFile,
    spawns,
    tests,
  };
}

function semanticEvidenceHash(
  evidence: { role: string; path: string },
  root: string,
): { evidence: LaneTransitionEvidence; reduction?: ContractReductionCapture } {
  const role = identifier(evidence.role, "semantic evidence role");
  const evidencePath = safePath(evidence.path, "semantic evidence path");
  let bytes: Buffer;
  try {
    bytes = readFileSync(resolveRepositoryPath(evidencePath, root));
  } catch (error) {
    return fail(
      "CAPTURE_LANE_TRANSITION_EVIDENCE",
      `${evidencePath} cannot be read: ${error instanceof Error ? error.message : String(error)}`,
    );
  }
  if (evidencePath.endsWith(".capture.json")) {
    let parsed: unknown;
    try {
      parsed = JSON.parse(bytes.toString("utf8"));
    } catch (error) {
      return fail(
        "CAPTURE_LANE_TRANSITION_EVIDENCE",
        `${evidencePath} is not valid JSON: ${
          error instanceof Error ? error.message : String(error)
        }`,
      );
    }
    const reduction = validateContractReduction(parsed);
    const reductionHash = hashContractReduction(reduction);
    if (reduction.proof.capture.sha256 !== reductionHash) {
      return fail(
        "CAPTURE_LANE_TRANSITION_EVIDENCE",
        `${evidencePath} proof.capture.sha256 does not match its semantic hash`,
      );
    }
    return {
      evidence: { role, path: evidencePath, sha256: reductionHash },
      reduction,
    };
  }
  return {
    evidence: {
      role,
      path: evidencePath,
      sha256: createHash("sha256").update(bytes).digest("hex"),
    },
  };
}

function exactPrefixReduction(
  semantic: readonly { evidence: LaneTransitionEvidence; reduction?: ContractReductionCapture }[],
  removedContractId: string,
  removedFile: string,
): ContractReductionCapture {
  const evidence = semantic.find((item) => item.evidence.role === "exact-prefix-capture")
    ?.reduction;
  if (!evidence) {
    return fail(
      "CAPTURE_LANE_TRANSITION_EVIDENCE",
      "exact-prefix transition requires exact-prefix-capture reduction evidence",
    );
  }
  if (
    evidence.proof.removedContractId === removedContractId
    && evidence.contract.source.file === removedFile
  ) {
    return evidence;
  }
  return fail(
    "CAPTURE_LANE_TRANSITION_EVIDENCE",
    "exact-prefix evidence does not bind to the removed contract and file",
  );
}

function readRemovedContract(
  manifestPath: string | undefined,
  removedContractId: string,
  removedFile: string,
  root: string,
): ContractManifestContract {
  if (!manifestPath) {
    return fail(
      "CAPTURE_LANE_TRANSITION_CLI",
      "pal-relocation requires --removed-manifest",
    );
  }
  const input = inputBytes(manifestPath, root, "removed manifest");
  let parsed: unknown;
  try {
    parsed = JSON.parse(input.raw);
  } catch (error) {
    return fail(
      "CAPTURE_LANE_TRANSITION_INPUT",
      `${input.path} is not valid JSON: ${error instanceof Error ? error.message : String(error)}`,
    );
  }
  const manifest = validateContractManifest(parsed as ContractManifest);
  const contract = manifest.contracts.find((item) => item.id === removedContractId);
  if (!contract) {
    return fail(
      "CAPTURE_LANE_TRANSITION_INPUT",
      `${input.path} does not contain removed contract ${removedContractId}`,
    );
  }
  if (contract.source.file !== removedFile) {
    return fail(
      "CAPTURE_LANE_TRANSITION_INPUT",
      `${input.path} removed contract ${removedContractId} does not bind ${removedFile}`,
    );
  }
  return contract;
}

export function parseArgs(args: readonly string[]): CaptureContractLaneTransitionOptions {
  const options: Partial<CaptureContractLaneTransitionOptions> = { semanticEvidence: [] };
  for (let index = 0; index < args.length; index += 1) {
    const flag = args[index];
    const next = (): string => {
      const value = args[index + 1];
      if (value === undefined) {
        return fail("CAPTURE_LANE_TRANSITION_CLI", `${flag} requires a value`);
      }
      index += 1;
      return value;
    };
    switch (flag) {
      case "--kind": {
        const value = next();
        if (value !== "exact-prefix" && value !== "pal-relocation" && value !== "setup-trim") {
          return fail(
            "CAPTURE_LANE_TRANSITION_CLI",
            "--kind must be exact-prefix, pal-relocation, or setup-trim",
          );
        }
        options.kind = value;
        break;
      }
      case "--pre-runner-report":
        options.preRunnerReport = next();
        break;
      case "--post-runner-report":
        options.postRunnerReport = next();
        break;
      case "--pre-ledger":
        options.preLedger = next();
        break;
      case "--removed-contract-id":
        options.removedContractId = next();
        break;
      case "--removed-file":
        options.removedFile = next();
        break;
      case "--removed-manifest":
        options.removedManifest = next();
        break;
      case "--semantic-evidence": {
        const value = next();
        const separator = value.indexOf("=");
        if (separator <= 0 || separator === value.length - 1) {
          return fail(
            "CAPTURE_LANE_TRANSITION_CLI",
            "--semantic-evidence must be role=path",
          );
        }
        options.semanticEvidence?.push({
          role: value.slice(0, separator),
          path: value.slice(separator + 1),
        });
        break;
      }
      case "--output":
        options.output = next();
        break;
      case "--lifecycle-id":
        options.lifecycleId = next();
        break;
      case "--force":
        options.force = true;
        break;
      default:
        return fail("CAPTURE_LANE_TRANSITION_CLI", `unknown argument ${flag}`);
    }
  }
  for (const key of [
    "preRunnerReport",
    "postRunnerReport",
    "preLedger",
    "removedContractId",
    "removedFile",
    "output",
    "lifecycleId",
    "kind",
  ] as const) {
    if (!options[key]) {
      return fail("CAPTURE_LANE_TRANSITION_CLI", `${key} is required`);
    }
  }
  if (!options.semanticEvidence || options.semanticEvidence.length === 0) {
    return fail("CAPTURE_LANE_TRANSITION_CLI", "at least one --semantic-evidence is required");
  }
  return options as CaptureContractLaneTransitionOptions;
}

export function captureContractLaneTransition(
  options: CaptureContractLaneTransitionOptions,
): LaneTransitionSidecar {
  const root = realpathSync(options.root ?? getRepositoryRoot());
  const output = outputPath(options.output, root);
  if (existsSync(output.absolute) && !options.force) {
    return fail(
      "CAPTURE_LANE_TRANSITION_OUTPUT",
      `${output.relative} already exists; pass --force to overwrite`,
    );
  }
  const preRunnerInput = inputBytes(options.preRunnerReport, root, "pre runner report");
  const postRunnerInput = inputBytes(options.postRunnerReport, root, "post runner report");
  if (!options.preLedger) {
    return fail("CAPTURE_LANE_TRANSITION_CLI", "preLedger is required");
  }
  const preRunner = projectRunnerEvidence(preRunnerInput);
  const postRunner = projectRunnerEvidence(postRunnerInput);
  const preSummary = summarizeRunnerCapture(preRunner);
  const postSummary = summarizeRunnerCapture(postRunner);
  const kind = options.kind;
  if (preSummary.unrecorded !== 0 || postSummary.unrecorded !== 0) {
    return fail(
      "CAPTURE_LANE_TRANSITION_RUNNER",
      "runner reports must not contain unrecorded git spawns",
    );
  }
  const removedFile = safePath(options.removedFile, "removed file");
  const removedContractId = identifier(options.removedContractId, "removed contract id");
  const lifecycleId = identifier(options.lifecycleId, "lifecycle id");
  if (kind !== "setup-trim") {
    removedRunnerFile(preRunner, removedFile);
  }
  assertLaneTransitionEvidencePaths(kind, options.semanticEvidence);
  const semantic = options.semanticEvidence.map((evidence) =>
    semanticEvidenceHash(evidence, root)
  );
  let removedContract: ContractManifestContract | undefined;
  let exactReduction: ContractReductionCapture | undefined;
  if (kind === "exact-prefix") {
    exactReduction = exactPrefixReduction(semantic, removedContractId, removedFile);
  } else if (kind === "pal-relocation") {
    removedContract = readRemovedContract(
      options.removedManifest,
      removedContractId,
      removedFile,
      root,
    );
  }
  const removedLedger = projectRemovedLedger(
    inputBytes(options.preLedger, root, "pre ledger"),
    removedFile,
  );
  const delta = deriveLaneTransitionDelta(preRunner, postRunner, removedFile, removedLedger, kind);
  if (
    exactReduction
    && (
      removedLedger.spawns !== -exactReduction.proof.ledger.delta
      || removedLedger.tests !== -exactReduction.proof.ledger.tests.delta
      || delta.attributedSpawns !== exactReduction.proof.ledger.delta
      || delta.measuredSpawns !== exactReduction.proof.perf.delta
      || delta.tests !== exactReduction.proof.ledger.tests.delta
      || delta.files !== exactReduction.proof.ledger.files.delta
    )
  ) {
    return fail(
      "CAPTURE_LANE_TRANSITION_EVIDENCE",
      "exact-prefix runner deltas do not match the reduction proof deltas",
    );
  }
  const sidecar: LaneTransitionSidecar = {
    schemaVersion: 1,
    generatedAt: new Date().toISOString(),
    transition: {
      type: LANE_TRANSITION_TYPE,
      kind,
      lifecycleId,
      capture: {
        path: output.relative,
        sha256: "0".repeat(64),
      },
      support: {
        removedContractId,
        removedFile,
      },
      ...(removedContract ? { removedContract } : {}),
      semanticEvidence: semantic.map((item) => item.evidence),
      removedLedger,
      preRunner,
      postRunner,
      delta,
    },
  };
  sidecar.transition.capture.sha256 = hashLaneTransition(sidecar);
  const validated = validateLaneTransition(sidecar);
  mkdirSync(path.dirname(output.absolute), { recursive: true });
  writeFileSync(output.absolute, `${JSON.stringify(validated, null, 2)}\n`, "utf8");
  return validated;
}

function main(args: readonly string[]): void {
  try {
    const result = captureContractLaneTransition(parseArgs(args));
    console.log(JSON.stringify({
      output: result.transition.capture.path,
      sha256: result.transition.capture.sha256,
      delta: result.transition.delta,
    }));
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    process.exitCode = 1;
  }
}

const invokedPath = process.argv[1];
if (
  invokedPath !== undefined
  && path.resolve(invokedPath) === fileURLToPath(import.meta.url)
) {
  main(process.argv.slice(2));
}
