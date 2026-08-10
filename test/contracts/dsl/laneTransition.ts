import { createHash } from "node:crypto";
import { assertSafeRepoRelativePath } from "../../support/repoRoot.js";
import {
  validateContractManifest,
  type ContractManifest,
  type ContractManifestContract,
} from "./manifest.js";

export const LANE_TRANSITION_TYPE = "lane-transition/v1" as const;
export const LANE_TRANSITION_GENESIS_TYPE = "lane-transition-genesis/v1" as const;
export const LANE_CHECKPOINT_TYPE = "lane-checkpoint/v1" as const;
export const LANE_TRANSITION_KINDS = ["exact-prefix", "pal-relocation", "setup-trim"] as const;
export type LaneTransitionKind = typeof LANE_TRANSITION_KINDS[number];
export const LANE_CHECKPOINT_PREDECESSOR_KINDS = [
  "lane-transition-genesis",
  "lane-transition",
] as const;
export type LaneCheckpointPredecessorKind =
  typeof LANE_CHECKPOINT_PREDECESSOR_KINDS[number];
export const GENESIS_EVIDENCE_ROLES = [
  "exact-prefix-capture",
  "perf-budget-snapshot",
] as const;
export const EXACT_PREFIX_TRANSITION_ROLES = ["exact-prefix-capture"] as const;
export const PAL_RELOCATION_TRANSITION_ROLES = [
  "replacement-component",
  "residual-real-git-boundary",
  "relocation-oracle",
] as const;
export const SETUP_TRIM_TRANSITION_ROLES = [
  "setup-trim-subject",
  "setup-trim-oracle",
] as const;

export interface LaneTransitionTotals {
  attributedSpawns: number;
  measuredSpawns: number;
  descendantSpawns: number;
  tests: number;
  files: number;
}

export interface LaneTransitionEvidence {
  role: string;
  path: string;
  sha256: string;
}

export interface LaneTransitionGenesis {
  schemaVersion: 1;
  generatedAt: string;
  genesis: LaneTransitionTotals & {
    type: typeof LANE_TRANSITION_GENESIS_TYPE;
    raiseSum: number;
    evidence: LaneTransitionEvidence[];
  };
}

export interface LaneRunnerEvidence {
  original: {
    path: string;
    sha256: string;
    bytes: number;
  };
  totals: {
    parent: number;
    descendantSpawns: number;
    tests: number;
    files: number;
    unrecorded: number;
  };
  files: Array<{
    file: string;
    gitSpawns: number;
    descendantGitSpawns: number;
    tests: number;
    gitCallCount: number;
  }>;
}

export interface LaneRunnerReportProjection {
  totals: LaneRunnerEvidence["totals"];
  files: LaneRunnerEvidence["files"];
}

export interface LaneRemovedLedgerEvidence {
  path: string;
  sha256: string;
  bytes: number;
  file: string;
  spawns: number;
  tests: number;
}

export interface LaneTransitionSidecar {
  schemaVersion: 1;
  generatedAt: string;
  transition: {
    type: typeof LANE_TRANSITION_TYPE;
    kind: LaneTransitionKind;
    lifecycleId: string;
    capture: {
      path: string;
      sha256: string;
    };
    support: {
      removedContractId: string;
      removedFile: string;
    };
    removedContract?: ContractManifestContract;
    semanticEvidence: LaneTransitionEvidence[];
    removedLedger: LaneRemovedLedgerEvidence;
    preRunner: LaneRunnerEvidence;
    postRunner: LaneRunnerEvidence;
    delta: LaneTransitionTotals;
  };
}

export interface RunnerSummary {
  parent: number;
  descendantSpawns: number;
  tests: number;
  files: string[];
  unrecorded: number;
}

export interface RemovedRunnerFile {
  gitSpawns: number;
  descendantGitSpawns: number;
  tests: number;
}

export interface LaneCheckpointPredecessor {
  kind: LaneCheckpointPredecessorKind;
  lifecycleId: string;
  path: string;
  sha256: string;
}

export interface LaneCheckpointSidecar {
  schemaVersion: 1;
  generatedAt: string;
  checkpoint: {
    type: typeof LANE_CHECKPOINT_TYPE;
    lifecycleId: string;
    capture: {
      path: string;
      sha256: string;
    };
    predecessors: LaneCheckpointPredecessor[];
    frontier: LaneTransitionTotals & {
      raiseSum: number;
    };
    gapAttribution?: {
      path: string;
      sha256: string;
    };
  };
}

export class LaneTransitionValidationError extends Error {
  readonly code: string;

  constructor(code: string, message: string) {
    super(`${code}: ${message}`);
    this.name = "LaneTransitionValidationError";
    this.code = code;
  }
}

function fail(code: string, message: string): never {
  throw new LaneTransitionValidationError(code, message);
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function record(value: unknown, description: string): Record<string, unknown> {
  if (!isRecord(value)) {
    return fail("LANE_TRANSITION_INPUT", `${description} must be an object`);
  }
  return value;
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
        "LANE_TRANSITION_INPUT_UNKNOWN_FIELD",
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
      fail("LANE_TRANSITION_INPUT_MISSING_FIELD", `${description}.${key} is required`);
    }
  }
}

function text(value: unknown, description: string): string {
  if (typeof value !== "string" || value.length === 0) {
    return fail("LANE_TRANSITION_INPUT", `${description} must be a non-empty string`);
  }
  return value;
}

function identifier(value: unknown, description: string): string {
  const result = text(value, description);
  if (!/^[A-Za-z0-9][A-Za-z0-9._:-]*$/u.test(result)) {
    return fail("LANE_TRANSITION_INPUT", `${description} must be an identifier`);
  }
  return result;
}

function transitionKind(value: unknown, description: string): LaneTransitionKind {
  const result = text(value, description);
  if (!LANE_TRANSITION_KINDS.includes(result as LaneTransitionKind)) {
    return fail(
      "LANE_TRANSITION_INPUT",
      `${description} must be exact-prefix or pal-relocation`,
    );
  }
  return result as LaneTransitionKind;
}

function dateText(value: unknown, description: string): string {
  const result = text(value, description);
  if (Number.isNaN(Date.parse(result))) {
    return fail("LANE_TRANSITION_INPUT", `${description} must be an ISO date string`);
  }
  return result;
}

function sha256(value: unknown, description: string): string {
  const result = text(value, description);
  if (!/^[a-f0-9]{64}$/u.test(result)) {
    return fail("LANE_TRANSITION_INPUT", `${description} must be a sha256 hex digest`);
  }
  return result;
}

function safePath(value: unknown, description: string): string {
  try {
    return assertSafeRepoRelativePath(value, description);
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    return fail(
      "LANE_TRANSITION_PATH",
      message.startsWith("CAPTURE_PATH: ")
        ? message.slice("CAPTURE_PATH: ".length)
        : message,
    );
  }
}

function integer(value: unknown, description: string): number {
  if (typeof value !== "number" || !Number.isSafeInteger(value)) {
    return fail("LANE_TRANSITION_INPUT", `${description} must be a safe integer`);
  }
  return value;
}

function nonNegativeInteger(value: unknown, description: string): number {
  const result = integer(value, description);
  if (result < 0) {
    return fail("LANE_TRANSITION_INPUT", `${description} must be >= 0`);
  }
  return result;
}

function nonPositiveInteger(value: unknown, description: string): number {
  const result = integer(value, description);
  if (result > 0) {
    return fail("LANE_TRANSITION_INPUT", `${description} must be <= 0`);
  }
  return result;
}

function negativeInteger(value: unknown, description: string): number {
  const result = nonPositiveInteger(value, description);
  if (result >= 0) {
    return fail("LANE_TRANSITION_INPUT", `${description} must be < 0`);
  }
  return result;
}

function codeUnitCompare(left: string, right: string): number {
  return left < right ? -1 : left > right ? 1 : 0;
}

function sameMembers(
  actual: readonly string[],
  expected: readonly string[],
): boolean {
  const left = [...actual].sort(codeUnitCompare);
  const right = [...expected].sort(codeUnitCompare);
  return left.length === right.length
    && left.every((value, index) => value === right[index]);
}

function requireExactRoles(
  evidence: readonly LaneTransitionEvidence[],
  expected: readonly string[],
  description: string,
): void {
  const roles = evidence.map((item) => item.role);
  if (!sameMembers(roles, expected)) {
    fail(
      "LANE_TRANSITION_INPUT",
      `${description} roles must be exactly ${expected.join(", ")}`,
    );
  }
}

function isImmediateTestFile(path: string, directory: string): boolean {
  return path.startsWith(directory)
    && path.endsWith(".test.ts")
    && !path.slice(directory.length).includes("/");
}

export function assertLaneTransitionEvidencePaths(
  kind: LaneTransitionKind,
  evidence: readonly Pick<LaneTransitionEvidence, "role" | "path">[],
): void {
  const byRole = new Map(evidence.map((item) => [item.role, item.path]));
  if (kind === "setup-trim") {
    const subject = byRole.get("setup-trim-subject");
    if (!subject?.startsWith("test/contracts/") || !subject.endsWith(".test.ts")) {
      fail(
        "LANE_TRANSITION_INPUT",
        "setup-trim-subject evidence must be under test/contracts/**/*.test.ts",
      );
    }
    const oracle = byRole.get("setup-trim-oracle");
    if (!oracle || (!oracle.startsWith("test/") && !oracle.startsWith("docs/"))) {
      fail(
        "LANE_TRANSITION_INPUT",
        "setup-trim-oracle evidence must be under test/ or docs/",
      );
    }
    return;
  }
  if (kind === "exact-prefix") {
    const path = byRole.get("exact-prefix-capture");
    if (!path?.startsWith("test/contracts/dsl/reductions/") || !path.endsWith(".capture.json")) {
      fail(
        "LANE_TRANSITION_INPUT",
        "exact-prefix-capture evidence must be a reduction capture under test/contracts/dsl/reductions",
      );
    }
    return;
  }
  const replacement = byRole.get("replacement-component");
  if (!replacement || !isImmediateTestFile(replacement, "test/component/")) {
    fail(
      "LANE_TRANSITION_INPUT",
      "replacement-component evidence must be under test/component/*.test.ts",
    );
  }
  const residual = byRole.get("residual-real-git-boundary");
  if (!residual?.startsWith("test/contracts/") || !residual.endsWith(".test.ts")) {
    fail(
      "LANE_TRANSITION_INPUT",
      "residual-real-git-boundary evidence must be under test/contracts/**/*.test.ts",
    );
  }
  const oracle = byRole.get("relocation-oracle");
  if (!oracle || !isImmediateTestFile(oracle, "test/unit/")) {
    fail(
      "LANE_TRANSITION_INPUT",
      "relocation-oracle evidence must be under test/unit/*.test.ts",
    );
  }
}

function stableJsonValue(value: unknown): unknown {
  if (Array.isArray(value)) {
    return value.map((item) => stableJsonValue(item));
  }
  if (isRecord(value)) {
    return Object.fromEntries(
      Object.keys(value)
        .sort(codeUnitCompare)
        .map((key) => [key, stableJsonValue(value[key])]),
    );
  }
  return value;
}

function validateRunnerEvidence(value: unknown, description: string): LaneRunnerEvidence {
  const input = record(value, description);
  exactKeys(input, ["original", "totals", "files"], description);
  requiredKeys(input, ["original", "totals", "files"], description);
  const original = record(input.original, `${description}.original`);
  exactKeys(original, ["path", "sha256", "bytes"], `${description}.original`);
  requiredKeys(original, ["path", "sha256", "bytes"], `${description}.original`);
  const totals = record(input.totals, `${description}.totals`);
  exactKeys(
    totals,
    ["parent", "descendantSpawns", "tests", "files", "unrecorded"],
    `${description}.totals`,
  );
  requiredKeys(
    totals,
    ["parent", "descendantSpawns", "tests", "files", "unrecorded"],
    `${description}.totals`,
  );
  if (!Array.isArray(input.files)) {
    return fail("LANE_TRANSITION_INPUT", `${description}.files must be an array`);
  }
  const files = input.files.map((value, index) => {
    const file = record(value, `${description}.files[${index}]`);
    exactKeys(
      file,
      ["file", "gitSpawns", "descendantGitSpawns", "tests", "gitCallCount"],
      `${description}.files[${index}]`,
    );
    requiredKeys(
      file,
      ["file", "gitSpawns", "descendantGitSpawns", "tests", "gitCallCount"],
      `${description}.files[${index}]`,
    );
    return {
      file: safePath(file.file, `${description}.files[${index}].file`),
      gitSpawns: nonNegativeInteger(file.gitSpawns, `${description}.files[${index}].gitSpawns`),
      descendantGitSpawns: nonNegativeInteger(
        file.descendantGitSpawns,
        `${description}.files[${index}].descendantGitSpawns`,
      ),
      tests: nonNegativeInteger(file.tests, `${description}.files[${index}].tests`),
      gitCallCount: nonNegativeInteger(
        file.gitCallCount,
        `${description}.files[${index}].gitCallCount`,
      ),
    };
  }).sort((left, right) => codeUnitCompare(left.file, right.file));
  const parent = files.reduce((sum, file) => sum + file.gitSpawns, 0);
  const descendant = files.reduce((sum, file) => sum + file.descendantGitSpawns, 0);
  const tests = files.reduce((sum, file) => sum + file.tests, 0);
  if (
    parent !== nonNegativeInteger(totals.parent, `${description}.totals.parent`)
    || descendant !== nonNegativeInteger(
      totals.descendantSpawns,
      `${description}.totals.descendantSpawns`,
    )
    || tests !== nonNegativeInteger(totals.tests, `${description}.totals.tests`)
    || files.length !== nonNegativeInteger(totals.files, `${description}.totals.files`)
  ) {
    return fail("LANE_TRANSITION_INPUT", `${description} totals do not match files`);
  }
  return {
    original: {
      path: safePath(original.path, `${description}.original.path`),
      sha256: sha256(original.sha256, `${description}.original.sha256`),
      bytes: nonNegativeInteger(original.bytes, `${description}.original.bytes`),
    },
    totals: {
      parent,
      descendantSpawns: descendant,
      tests,
      files: files.length,
      unrecorded: nonNegativeInteger(totals.unrecorded, `${description}.totals.unrecorded`),
    },
    files,
  };
}

export function projectLaneRunnerReport(
  value: unknown,
  description = "runner report",
): LaneRunnerReportProjection {
  const report = record(value, description);
  if (!Array.isArray(report.files)) {
    return fail("LANE_TRANSITION_RUNNER", `${description}.files must be an array`);
  }
  const rows = report.files.map((value, index) => {
    const file = record(value, `${description}.files[${index}]`);
    const gitCalls = Array.isArray(file.gitCalls) ? file.gitCalls.length : 0;
    return {
      file: safePath(file.file, `${description}.files[${index}].file`),
      gitSpawns: nonNegativeInteger(
        file.gitSpawns ?? 0,
        `${description}.files[${index}].gitSpawns`,
      ),
      descendantGitSpawns: nonNegativeInteger(
        file.descendantGitSpawns ?? 0,
        `${description}.files[${index}].descendantGitSpawns`,
      ),
      tests: nonNegativeInteger(file.tests ?? 0, `${description}.files[${index}].tests`),
      gitCallCount: nonNegativeInteger(gitCalls, `${description}.files[${index}].gitCallCount`),
      unrecorded: nonNegativeInteger(
        file.unrecordedGitSpawns ?? 0,
        `${description}.files[${index}].unrecordedGitSpawns`,
      ),
    };
  }).sort((left, right) => codeUnitCompare(left.file, right.file));
  return {
    totals: {
      parent: rows.reduce((sum, file) => sum + file.gitSpawns, 0),
      descendantSpawns: rows.reduce((sum, file) => sum + file.descendantGitSpawns, 0),
      tests: rows.reduce((sum, file) => sum + file.tests, 0),
      files: rows.length,
      unrecorded: rows.reduce((sum, file) => sum + file.unrecorded, 0),
    },
    files: rows.map(({ unrecorded: _unrecorded, ...file }) => file),
  };
}

function validateRemovedLedgerEvidence(
  value: unknown,
  description: string,
): LaneRemovedLedgerEvidence {
  const ledger = record(value, description);
  exactKeys(ledger, [ "path", "sha256", "bytes", "file", "spawns", "tests" ], description);
  requiredKeys(ledger, [ "path", "sha256", "bytes", "file", "spawns", "tests" ], description);
  return {
    path: safePath(ledger.path, `${description}.path`),
    sha256: sha256(ledger.sha256, `${description}.sha256`),
    bytes: nonNegativeInteger(ledger.bytes, `${description}.bytes`),
    file: safePath(ledger.file, `${description}.file`),
    spawns: nonNegativeInteger(ledger.spawns, `${description}.spawns`),
    tests: nonNegativeInteger(ledger.tests, `${description}.tests`),
  };
}

function validateEvidence(value: unknown, description: string): LaneTransitionEvidence {
  const evidence = record(value, description);
  exactKeys(evidence, ["role", "path", "sha256"], description);
  requiredKeys(evidence, ["role", "path", "sha256"], description);
  return {
    role: identifier(evidence.role, `${description}.role`),
    path: safePath(evidence.path, `${description}.path`),
    sha256: sha256(evidence.sha256, `${description}.sha256`),
  };
}

function validateRemovedContract(
  value: unknown,
  description: string,
): ContractManifestContract {
  const manifest = validateContractManifest({
    schemaVersion: 1,
    contracts: [value],
  } as ContractManifest);
  const contract = manifest.contracts[0];
  if (!contract) {
    return fail("LANE_TRANSITION_INPUT", `${description} must be a contract`);
  }
  return contract;
}

function validateTotals(
  value: Record<string, unknown>,
  description: string,
  mode: "genesis" | "delta",
  kind?: LaneTransitionKind,
): LaneTransitionTotals {
  const attributedSpawns = mode === "genesis"
    ? nonNegativeInteger(value.attributedSpawns, `${description}.attributedSpawns`)
    : negativeInteger(value.attributedSpawns, `${description}.attributedSpawns`);
  const measuredSpawns = mode === "genesis"
    ? nonNegativeInteger(value.measuredSpawns, `${description}.measuredSpawns`)
    : nonPositiveInteger(value.measuredSpawns, `${description}.measuredSpawns`);
  const descendantSpawns = mode === "genesis"
    ? nonNegativeInteger(value.descendantSpawns, `${description}.descendantSpawns`)
    : nonPositiveInteger(value.descendantSpawns, `${description}.descendantSpawns`);
  if (mode === "genesis") {
    return {
      attributedSpawns,
      measuredSpawns,
      descendantSpawns,
      tests: nonNegativeInteger(value.tests, `${description}.tests`),
      files: nonNegativeInteger(value.files, `${description}.files`),
    };
  }
  if (kind === "setup-trim") {
    const tests = nonPositiveInteger(value.tests, `${description}.tests`);
    const files = nonPositiveInteger(value.files, `${description}.files`);
    if (tests !== 0) {
      return fail("LANE_TRANSITION_INPUT", `${description}.tests must be exactly 0 for setup-trim`);
    }
    if (files !== 0) {
      return fail("LANE_TRANSITION_INPUT", `${description}.files must be exactly 0 for setup-trim`);
    }
    return { attributedSpawns, measuredSpawns, descendantSpawns, tests, files };
  }
  const tests = negativeInteger(value.tests, `${description}.tests`);
  const files = negativeInteger(value.files, `${description}.files`);
  if (files !== -1) {
    return fail("LANE_TRANSITION_INPUT", `${description}.files must be exactly -1`);
  }
  return { attributedSpawns, measuredSpawns, descendantSpawns, tests, files };
}

export function validateLaneTransitionGenesis(value: unknown): LaneTransitionGenesis {
  const item = record(value, "lane transition genesis");
  exactKeys(item, ["schemaVersion", "generatedAt", "genesis"], "lane transition genesis");
  requiredKeys(item, ["schemaVersion", "generatedAt", "genesis"], "lane transition genesis");
  if (item.schemaVersion !== 1) {
    return fail("LANE_TRANSITION_INPUT", "lane transition genesis schemaVersion must be 1");
  }
  const genesis = record(item.genesis, "genesis");
  exactKeys(
    genesis,
    [
      "type",
      "attributedSpawns",
      "measuredSpawns",
      "descendantSpawns",
      "tests",
      "files",
      "raiseSum",
      "evidence",
    ],
    "genesis",
  );
  requiredKeys(
    genesis,
    [
      "type",
      "attributedSpawns",
      "measuredSpawns",
      "descendantSpawns",
      "tests",
      "files",
      "raiseSum",
      "evidence",
    ],
    "genesis",
  );
  if (genesis.type !== LANE_TRANSITION_GENESIS_TYPE) {
    return fail("LANE_TRANSITION_INPUT", `genesis.type must be ${LANE_TRANSITION_GENESIS_TYPE}`);
  }
  const evidence = Array.isArray(genesis.evidence)
    ? genesis.evidence.map((evidence, index) =>
      validateEvidence(evidence, `genesis.evidence[${index}]`)
    )
    : fail("LANE_TRANSITION_INPUT", "genesis.evidence must be an array");
  requireExactRoles(evidence, GENESIS_EVIDENCE_ROLES, "genesis.evidence");
  return {
    schemaVersion: 1,
    generatedAt: dateText(item.generatedAt, "generatedAt"),
    genesis: {
      type: LANE_TRANSITION_GENESIS_TYPE,
      ...validateTotals(genesis, "genesis", "genesis"),
      raiseSum: nonNegativeInteger(genesis.raiseSum, "genesis.raiseSum"),
      evidence,
    },
  };
}

export function validateLaneTransition(value: unknown): LaneTransitionSidecar {
  const item = record(value, "lane transition sidecar");
  exactKeys(item, ["schemaVersion", "generatedAt", "transition"], "lane transition sidecar");
  requiredKeys(item, ["schemaVersion", "generatedAt", "transition"], "lane transition sidecar");
  if (item.schemaVersion !== 1) {
    return fail("LANE_TRANSITION_INPUT", "lane transition schemaVersion must be 1");
  }
  const transition = record(item.transition, "transition");
  exactKeys(
    transition,
    [
      "type",
      "kind",
      "lifecycleId",
      "capture",
      "support",
      "removedContract",
      "semanticEvidence",
      "removedLedger",
      "preRunner",
      "postRunner",
      "delta",
    ],
    "transition",
  );
  requiredKeys(
    transition,
    [
      "type",
      "kind",
      "lifecycleId",
      "capture",
      "support",
      "semanticEvidence",
      "removedLedger",
      "preRunner",
      "postRunner",
      "delta",
    ],
    "transition",
  );
  if (transition.type !== LANE_TRANSITION_TYPE) {
    return fail("LANE_TRANSITION_INPUT", `transition.type must be ${LANE_TRANSITION_TYPE}`);
  }
  const capture = record(transition.capture, "transition.capture");
  exactKeys(capture, ["path", "sha256"], "transition.capture");
  requiredKeys(capture, ["path", "sha256"], "transition.capture");
  const support = record(transition.support, "transition.support");
  exactKeys(support, ["removedContractId", "removedFile"], "transition.support");
  requiredKeys(support, ["removedContractId", "removedFile"], "transition.support");
  if (!Array.isArray(transition.semanticEvidence) || transition.semanticEvidence.length === 0) {
    return fail(
      "LANE_TRANSITION_INPUT",
      "transition.semanticEvidence must be a non-empty array",
    );
  }
  const semanticEvidence = transition.semanticEvidence.map((evidence, index) =>
    validateEvidence(evidence, `transition.semanticEvidence[${index}]`)
  );
  const roles = new Set<string>();
  const paths = new Set<string>();
  for (const evidence of semanticEvidence) {
    if (roles.has(evidence.role)) {
      return fail("LANE_TRANSITION_INPUT", `duplicate semantic evidence role ${evidence.role}`);
    }
    if (paths.has(evidence.path)) {
      return fail("LANE_TRANSITION_INPUT", `duplicate semantic evidence path ${evidence.path}`);
    }
    roles.add(evidence.role);
    paths.add(evidence.path);
  }
  const delta = record(transition.delta, "transition.delta");
  exactKeys(
    delta,
    ["attributedSpawns", "measuredSpawns", "descendantSpawns", "tests", "files"],
    "transition.delta",
  );
  requiredKeys(
    delta,
    ["attributedSpawns", "measuredSpawns", "descendantSpawns", "tests", "files"],
    "transition.delta",
  );
  const kind = transitionKind(transition.kind, "transition.kind");
  requireExactRoles(
    semanticEvidence,
    kind === "exact-prefix"
      ? EXACT_PREFIX_TRANSITION_ROLES
      : kind === "setup-trim"
        ? SETUP_TRIM_TRANSITION_ROLES
        : PAL_RELOCATION_TRANSITION_ROLES,
    "transition.semanticEvidence",
  );
  assertLaneTransitionEvidencePaths(kind, semanticEvidence);
  const removedContract = "removedContract" in transition
    ? validateRemovedContract(transition.removedContract, "transition.removedContract")
    : undefined;
  if (kind === "pal-relocation" && !removedContract) {
    return fail(
      "LANE_TRANSITION_INPUT",
      "transition.removedContract is required for pal-relocation",
    );
  }
  if ((kind === "exact-prefix" || kind === "setup-trim") && removedContract) {
    return fail(
      "LANE_TRANSITION_INPUT",
      "transition.removedContract is only allowed for pal-relocation",
    );
  }
  return {
    schemaVersion: 1,
    generatedAt: dateText(item.generatedAt, "generatedAt"),
    transition: {
      type: LANE_TRANSITION_TYPE,
      kind,
      lifecycleId: identifier(transition.lifecycleId, "transition.lifecycleId"),
      capture: {
        path: safePath(capture.path, "transition.capture.path"),
        sha256: sha256(capture.sha256, "transition.capture.sha256"),
      },
      support: {
        removedContractId: identifier(
          support.removedContractId,
          "transition.support.removedContractId",
        ),
        removedFile: safePath(support.removedFile, "transition.support.removedFile"),
      },
      ...(removedContract ? { removedContract } : {}),
      semanticEvidence,
      removedLedger: validateRemovedLedgerEvidence(
        transition.removedLedger,
        "transition.removedLedger",
      ),
      preRunner: validateRunnerEvidence(transition.preRunner, "transition.preRunner"),
      postRunner: validateRunnerEvidence(transition.postRunner, "transition.postRunner"),
      delta: validateTotals(delta, "transition.delta", "delta", kind),
    },
  };
}

/** The sole hash recipe for a lane-transition sidecar. */
export function hashLaneTransition(value: LaneTransitionSidecar | unknown): string {
  const sidecar = validateLaneTransition(value);
  const unsigned = {
    schemaVersion: sidecar.schemaVersion,
    generatedAt: sidecar.generatedAt,
    transition: {
      ...sidecar.transition,
      capture: {
        ...sidecar.transition.capture,
        sha256: "0".repeat(64),
      },
    },
  };
  return createHash("sha256")
    .update(JSON.stringify(stableJsonValue(unsigned)))
    .digest("hex");
}

export function assertLaneTransitionHash(value: LaneTransitionSidecar | unknown): void {
  const sidecar = validateLaneTransition(value);
  const expected = hashLaneTransition(sidecar);
  if (sidecar.transition.capture.sha256 !== expected) {
    return fail(
      "LANE_TRANSITION_HASH",
      `transition.capture.sha256 ${sidecar.transition.capture.sha256} does not match ${expected}`,
    );
  }
}

/**
 * Refresh one semantic-evidence file hash on a sealed transition and recompute
 * capture.sha256. Delta, runners, ledger, roles, and lifecycleId stay byte-stable
 * aside from the evidence sha and capture hash. Used when a shared relocation-oracle
 * file advances under a later PAL exit.
 */
export function refreshLaneTransitionEvidenceHash(
  value: LaneTransitionSidecar | unknown,
  evidencePath: string,
  nextSha256: string,
): LaneTransitionSidecar {
  const sidecar = validateLaneTransition(value);
  const path = safePath(evidencePath, "evidence path");
  const digest = sha256(nextSha256, "evidence sha256");
  const matches = sidecar.transition.semanticEvidence.filter((item) => item.path === path);
  if (matches.length !== 1) {
    return fail(
      "LANE_TRANSITION_EVIDENCE_REFRESH",
      `semantic evidence path ${path} must appear exactly once`,
    );
  }
  const next: LaneTransitionSidecar = {
    ...sidecar,
    transition: {
      ...sidecar.transition,
      semanticEvidence: sidecar.transition.semanticEvidence.map((item) =>
        item.path === path ? { ...item, sha256: digest } : item
      ),
      capture: {
        ...sidecar.transition.capture,
        sha256: "0".repeat(64),
      },
    },
  };
  next.transition.capture.sha256 = hashLaneTransition(next);
  return validateLaneTransition(next);
}

export function validateLaneCheckpoint(value: unknown): LaneCheckpointSidecar {
  const item = record(value, "lane checkpoint");
  exactKeys(item, ["schemaVersion", "generatedAt", "checkpoint"], "lane checkpoint");
  requiredKeys(item, ["schemaVersion", "generatedAt", "checkpoint"], "lane checkpoint");
  if (item.schemaVersion !== 1) {
    return fail("LANE_CHECKPOINT_INPUT", "lane checkpoint schemaVersion must be 1");
  }
  const checkpoint = record(item.checkpoint, "checkpoint");
  const allowed = [
    "type",
    "lifecycleId",
    "capture",
    "predecessors",
    "frontier",
    "gapAttribution",
  ];
  exactKeys(checkpoint, allowed, "checkpoint");
  requiredKeys(
    checkpoint,
    ["type", "lifecycleId", "capture", "predecessors", "frontier"],
    "checkpoint",
  );
  if (checkpoint.type !== LANE_CHECKPOINT_TYPE) {
    return fail("LANE_CHECKPOINT_INPUT", `checkpoint.type must be ${LANE_CHECKPOINT_TYPE}`);
  }
  const capture = record(checkpoint.capture, "checkpoint.capture");
  exactKeys(capture, ["path", "sha256"], "checkpoint.capture");
  requiredKeys(capture, ["path", "sha256"], "checkpoint.capture");
  if (!Array.isArray(checkpoint.predecessors) || checkpoint.predecessors.length === 0) {
    return fail("LANE_CHECKPOINT_INPUT", "checkpoint.predecessors must be a non-empty array");
  }
  const predecessors = checkpoint.predecessors.map((entry, index) => {
    const predecessor = record(entry, `checkpoint.predecessors[${index}]`);
    exactKeys(predecessor, ["kind", "lifecycleId", "path", "sha256"], `checkpoint.predecessors[${index}]`);
    requiredKeys(predecessor, ["kind", "lifecycleId", "path", "sha256"], `checkpoint.predecessors[${index}]`);
    const kindText = text(predecessor.kind, `checkpoint.predecessors[${index}].kind`);
    if (!LANE_CHECKPOINT_PREDECESSOR_KINDS.includes(kindText as LaneCheckpointPredecessorKind)) {
      return fail(
        "LANE_CHECKPOINT_INPUT",
        `checkpoint.predecessors[${index}].kind must be lane-transition-genesis or lane-transition`,
      );
    }
    return {
      kind: kindText as LaneCheckpointPredecessorKind,
      lifecycleId: identifier(
        predecessor.lifecycleId,
        `checkpoint.predecessors[${index}].lifecycleId`,
      ),
      path: safePath(predecessor.path, `checkpoint.predecessors[${index}].path`),
      sha256: sha256(predecessor.sha256, `checkpoint.predecessors[${index}].sha256`),
    };
  });
  const frontier = record(checkpoint.frontier, "checkpoint.frontier");
  exactKeys(
    frontier,
    [
      "attributedSpawns",
      "measuredSpawns",
      "descendantSpawns",
      "tests",
      "files",
      "raiseSum",
    ],
    "checkpoint.frontier",
  );
  requiredKeys(
    frontier,
    [
      "attributedSpawns",
      "measuredSpawns",
      "descendantSpawns",
      "tests",
      "files",
      "raiseSum",
    ],
    "checkpoint.frontier",
  );
  const totals = validateTotals(frontier, "checkpoint.frontier", "genesis");
  let gapAttribution: LaneCheckpointSidecar["checkpoint"]["gapAttribution"];
  if ("gapAttribution" in checkpoint) {
    const gap = record(checkpoint.gapAttribution, "checkpoint.gapAttribution");
    exactKeys(gap, ["path", "sha256"], "checkpoint.gapAttribution");
    requiredKeys(gap, ["path", "sha256"], "checkpoint.gapAttribution");
    gapAttribution = {
      path: safePath(gap.path, "checkpoint.gapAttribution.path"),
      sha256: sha256(gap.sha256, "checkpoint.gapAttribution.sha256"),
    };
  }
  return {
    schemaVersion: 1,
    generatedAt: dateText(item.generatedAt, "generatedAt"),
    checkpoint: {
      type: LANE_CHECKPOINT_TYPE,
      lifecycleId: identifier(checkpoint.lifecycleId, "checkpoint.lifecycleId"),
      capture: {
        path: safePath(capture.path, "checkpoint.capture.path"),
        sha256: sha256(capture.sha256, "checkpoint.capture.sha256"),
      },
      predecessors,
      frontier: {
        ...totals,
        raiseSum: nonNegativeInteger(frontier.raiseSum, "checkpoint.frontier.raiseSum"),
      },
      ...(gapAttribution ? { gapAttribution } : {}),
    },
  };
}

/** The sole hash recipe for a lane-checkpoint sidecar. */
export function hashLaneCheckpoint(value: LaneCheckpointSidecar | unknown): string {
  const sidecar = validateLaneCheckpoint(value);
  const unsigned = {
    schemaVersion: sidecar.schemaVersion,
    generatedAt: sidecar.generatedAt,
    checkpoint: {
      ...sidecar.checkpoint,
      capture: {
        ...sidecar.checkpoint.capture,
        sha256: "0".repeat(64),
      },
    },
  };
  return createHash("sha256")
    .update(JSON.stringify(stableJsonValue(unsigned)))
    .digest("hex");
}

export function assertLaneCheckpointHash(value: LaneCheckpointSidecar | unknown): void {
  const sidecar = validateLaneCheckpoint(value);
  const expected = hashLaneCheckpoint(sidecar);
  if (sidecar.checkpoint.capture.sha256 !== expected) {
    return fail(
      "LANE_CHECKPOINT_HASH",
      `checkpoint.capture.sha256 ${sidecar.checkpoint.capture.sha256} does not match ${expected}`,
    );
  }
}

export function summarizeRunnerCapture(capture: LaneRunnerEvidence): RunnerSummary {
  return {
    parent: capture.totals.parent,
    descendantSpawns: capture.totals.descendantSpawns,
    tests: capture.totals.tests,
    files: capture.files.map((file) => file.file).sort(),
    unrecorded: capture.totals.unrecorded,
  };
}

export function removedRunnerFile(
  capture: LaneRunnerEvidence,
  removedFile: string,
): RemovedRunnerFile {
  const safeRemovedFile = safePath(removedFile, "removed file");
  const matches = capture.files.filter((file) => file.file === safeRemovedFile);
  if (matches.length !== 1) {
    return fail(
      "LANE_TRANSITION_RUNNER",
      `runner evidence ${capture.original.path} must contain exactly one removed file record ${safeRemovedFile}`,
    );
  }
  const entry = matches[0];
  return {
    gitSpawns: entry.gitSpawns,
    descendantGitSpawns: entry.descendantGitSpawns,
    tests: entry.tests,
  };
}

export function deriveLaneTransitionDelta(
  preRunner: LaneRunnerEvidence,
  postRunner: LaneRunnerEvidence,
  removedFile: string,
  removedLedger: LaneRemovedLedgerEvidence,
  kind: LaneTransitionKind = "pal-relocation",
): LaneTransitionTotals {
  const safeRemovedFile = safePath(removedFile, "removed file");
  if (removedLedger.file !== safeRemovedFile) {
    return fail(
      "LANE_TRANSITION_LEDGER",
      `removed ledger file ${removedLedger.file} does not match ${safeRemovedFile}`,
    );
  }
  const preByFile = new Map(preRunner.files.map((file) => [file.file, file]));
  const postByFile = new Map(postRunner.files.map((file) => [file.file, file]));
  if (kind === "setup-trim") {
    const pre = preByFile.get(safeRemovedFile);
    const post = postByFile.get(safeRemovedFile);
    if (!pre || !post) {
      return fail(
        "LANE_TRANSITION_RUNNER",
        `setup-trim requires ${safeRemovedFile} in both pre and post runner evidence`,
      );
    }
    if (pre.tests !== post.tests || pre.descendantGitSpawns !== post.descendantGitSpawns) {
      return fail(
        "LANE_TRANSITION_RUNNER",
        `setup-trim must not change tests or descendant spawns on ${safeRemovedFile}`,
      );
    }
    if (post.gitSpawns >= pre.gitSpawns || post.gitCallCount >= pre.gitCallCount) {
      return fail(
        "LANE_TRANSITION_RUNNER",
        `setup-trim must lower gitSpawns and gitCallCount on ${safeRemovedFile}`,
      );
    }
    if (removedLedger.spawns !== pre.gitSpawns || removedLedger.tests !== pre.tests) {
      return fail(
        "LANE_TRANSITION_LEDGER",
        "setup-trim removedLedger must record the pre-trim file spawns and tests",
      );
    }
    for (const [file, preRow] of preByFile) {
      const postRow = postByFile.get(file);
      if (!postRow) {
        return fail(
          "LANE_TRANSITION_RUNNER",
          `setup-trim post runner evidence is missing retained file ${file}`,
        );
      }
      if (file === safeRemovedFile) {
        continue;
      }
      if (
        preRow.gitSpawns !== postRow.gitSpawns
        || preRow.descendantGitSpawns !== postRow.descendantGitSpawns
        || preRow.tests !== postRow.tests
        || preRow.gitCallCount !== postRow.gitCallCount
      ) {
        return fail(
          "LANE_TRANSITION_RUNNER",
          `setup-trim post runner evidence mutates non-subject file ${file}`,
        );
      }
    }
    for (const file of postByFile.keys()) {
      if (!preByFile.has(file)) {
        return fail(
          "LANE_TRANSITION_RUNNER",
          `setup-trim post runner evidence contains added file ${file}`,
        );
      }
    }
    const spawnDelta = post.gitSpawns - pre.gitSpawns;
    const callDelta = post.gitCallCount - pre.gitCallCount;
    if (spawnDelta !== callDelta) {
      return fail(
        "LANE_TRANSITION_RUNNER",
        "setup-trim gitSpawns delta must equal gitCallCount delta",
      );
    }
    return {
      attributedSpawns: spawnDelta,
      measuredSpawns: spawnDelta,
      descendantSpawns: 0,
      tests: 0,
      files: 0,
    };
  }
  const removed = removedRunnerFile(preRunner, safeRemovedFile);
  if (postByFile.has(safeRemovedFile)) {
    return fail(
      "LANE_TRANSITION_RUNNER",
      `post runner evidence must omit removed file ${safeRemovedFile}`,
    );
  }
  for (const file of postByFile.keys()) {
    if (!preByFile.has(file)) {
      return fail(
        "LANE_TRANSITION_RUNNER",
        `post runner evidence contains added file ${file}`,
      );
    }
  }
  for (const [file, pre] of preByFile) {
    if (file === safeRemovedFile) {
      continue;
    }
    const post = postByFile.get(file);
    if (!post) {
      return fail(
        "LANE_TRANSITION_RUNNER",
        `post runner evidence is missing retained file ${file}`,
      );
    }
    if (
      pre.gitSpawns !== post.gitSpawns
      || pre.descendantGitSpawns !== post.descendantGitSpawns
      || pre.tests !== post.tests
      || pre.gitCallCount !== post.gitCallCount
    ) {
      return fail(
        "LANE_TRANSITION_RUNNER",
        `post runner evidence mutates retained file ${file}`,
      );
    }
  }
  return {
    attributedSpawns: -removedLedger.spawns,
    measuredSpawns: -removed.gitSpawns,
    descendantSpawns: removed.descendantGitSpawns === 0 ? 0 : -removed.descendantGitSpawns,
    tests: -removedLedger.tests,
    files: -1,
  };
}

/**
 * Total order for standing chain fold: wider residual sets first, then higher
 * preRunner parent (so successive setup-trims on the same file count stay ordered).
 */
export function compareLaneTransitionChainOrder(
  left: LaneTransitionSidecar,
  right: LaneTransitionSidecar,
): number {
  const filesDelta =
    right.transition.preRunner.totals.files - left.transition.preRunner.totals.files;
  if (filesDelta !== 0) {
    return filesDelta;
  }
  const parentDelta =
    right.transition.preRunner.totals.parent - left.transition.preRunner.totals.parent;
  if (parentDelta !== 0) {
    return parentDelta;
  }
  return codeUnitCompare(left.transition.lifecycleId, right.transition.lifecycleId);
}

export function foldLaneTransitions(
  genesis: LaneTransitionGenesis | unknown,
  transitions: readonly unknown[],
  checkpoints: readonly unknown[] = [],
): LaneTransitionTotals {
  const root = validateLaneTransitionGenesis(genesis);
  const totals: LaneTransitionTotals = {
    attributedSpawns: root.genesis.attributedSpawns,
    measuredSpawns: root.genesis.measuredSpawns,
    descendantSpawns: root.genesis.descendantSpawns,
    tests: root.genesis.tests,
    files: root.genesis.files,
  };
  const lifecycleIds = new Set<string>();
  const removedContractIds = new Set<string>();
  const removedFiles = new Set<string>();
  const checkpointIds = new Set<string>();
  const sealedCheckpoints = checkpoints.map((value) => {
    const checkpoint = validateLaneCheckpoint(value);
    assertLaneCheckpointHash(checkpoint);
    if (checkpointIds.has(checkpoint.checkpoint.lifecycleId)) {
      return fail(
        "LANE_CHECKPOINT_DUPLICATE_ID",
        `duplicate checkpoint lifecycle id ${checkpoint.checkpoint.lifecycleId}`,
      );
    }
    checkpointIds.add(checkpoint.checkpoint.lifecycleId);
    return checkpoint;
  });
  const sealedTransitions = transitions.map((value) => {
    const sidecar = validateLaneTransition(value);
    assertLaneTransitionHash(sidecar);
    return sidecar;
  });
  // No checkpoints: commutative delta sum (historical contract). Checkpoints force
  // ordered fold so a frontier can absorb residual spawn drift between exits.
  if (sealedCheckpoints.length === 0) {
    for (const sidecar of sealedTransitions) {
      const { lifecycleId, support, delta } = sidecar.transition;
      if (lifecycleIds.has(lifecycleId)) {
        return fail("LANE_TRANSITION_DUPLICATE_ID", `duplicate lifecycle id ${lifecycleId}`);
      }
      if (removedContractIds.has(support.removedContractId)) {
        return fail(
          "LANE_TRANSITION_OVERLAP",
          `removed contract ${support.removedContractId} has multiple transition owners`,
        );
      }
      if (removedFiles.has(support.removedFile)) {
        return fail(
          "LANE_TRANSITION_OVERLAP",
          `removed file ${support.removedFile} has multiple transition owners`,
        );
      }
      lifecycleIds.add(lifecycleId);
      removedContractIds.add(support.removedContractId);
      if (sidecar.transition.kind !== "setup-trim") {
        removedFiles.add(support.removedFile);
      }
      totals.attributedSpawns += delta.attributedSpawns;
      totals.measuredSpawns += delta.measuredSpawns;
      totals.descendantSpawns += delta.descendantSpawns;
      totals.tests += delta.tests;
      totals.files += delta.files;
    }
    if (Object.values(totals).some((value) => value < 0)) {
      return fail("LANE_TRANSITION_FOLD", "lane transition fold produced a negative total");
    }
    return totals;
  }
  const sorted = [...sealedTransitions].sort(compareLaneTransitionChainOrder);
  const usedCheckpoints = new Set<string>();
  const appliedTransitionIds = new Set<string>();
  for (const sidecar of sorted) {
    const { lifecycleId, support, delta, preRunner } = sidecar.transition;
    if (lifecycleIds.has(lifecycleId)) {
      return fail("LANE_TRANSITION_DUPLICATE_ID", `duplicate lifecycle id ${lifecycleId}`);
    }
    if (removedContractIds.has(support.removedContractId)) {
      return fail(
        "LANE_TRANSITION_OVERLAP",
        `removed contract ${support.removedContractId} has multiple transition owners`,
      );
    }
    if (removedFiles.has(support.removedFile)) {
      return fail(
        "LANE_TRANSITION_OVERLAP",
        `removed file ${support.removedFile} has multiple transition owners`,
      );
    }
    if (!foldStateMatchesPreRunner(totals, preRunner.totals)) {
      const bridge = takeCheckpointBridge(
        sealedCheckpoints,
        usedCheckpoints,
        preRunner.totals,
        appliedTransitionIds,
      );
      if (!bridge) {
        return fail(
          "LANE_TRANSITION_FOLD",
          `no lane-checkpoint bridges into transition ${lifecycleId}`,
        );
      }
      totals.attributedSpawns = bridge.checkpoint.frontier.attributedSpawns;
      totals.measuredSpawns = bridge.checkpoint.frontier.measuredSpawns;
      totals.descendantSpawns = bridge.checkpoint.frontier.descendantSpawns;
      totals.tests = bridge.checkpoint.frontier.tests;
      totals.files = bridge.checkpoint.frontier.files;
      if (!foldStateMatchesPreRunner(totals, preRunner.totals)) {
        return fail(
          "LANE_TRANSITION_FOLD",
          `checkpoint ${bridge.checkpoint.lifecycleId} frontier does not match transition ${lifecycleId} preRunner totals`,
        );
      }
    }
    lifecycleIds.add(lifecycleId);
    removedContractIds.add(support.removedContractId);
    if (sidecar.transition.kind !== "setup-trim") {
      removedFiles.add(support.removedFile);
    }
    appliedTransitionIds.add(lifecycleId);
    totals.attributedSpawns += delta.attributedSpawns;
    totals.measuredSpawns += delta.measuredSpawns;
    totals.descendantSpawns += delta.descendantSpawns;
    totals.tests += delta.tests;
    totals.files += delta.files;
  }
  if (usedCheckpoints.size !== sealedCheckpoints.length) {
    return fail(
      "LANE_CHECKPOINT_UNUSED",
      "every lane-checkpoint must bridge exactly one transition discontinuity",
    );
  }
  if (Object.values(totals).some((value) => value < 0)) {
    return fail("LANE_TRANSITION_FOLD", "lane transition fold produced a negative total");
  }
  return totals;
}

type RunnerTotals = LaneRunnerEvidence["totals"];

function foldStateMatchesPreRunner(
  fold: LaneTransitionTotals,
  pre: RunnerTotals,
): boolean {
  return (
    fold.measuredSpawns === pre.parent
    && fold.descendantSpawns === pre.descendantSpawns
    && fold.tests === pre.tests
    && fold.files === pre.files
  );
}

function checkpointMatchesPreRunner(
  frontier: LaneTransitionTotals,
  pre: RunnerTotals,
): boolean {
  return (
    frontier.measuredSpawns === pre.parent
    && frontier.descendantSpawns === pre.descendantSpawns
    && frontier.tests === pre.tests
    && frontier.files === pre.files
  );
}

function takeCheckpointBridge(
  checkpoints: readonly LaneCheckpointSidecar[],
  used: Set<string>,
  target: RunnerTotals,
  appliedTransitionIds: ReadonlySet<string>,
): LaneCheckpointSidecar | undefined {
  for (const checkpoint of checkpoints) {
    const id = checkpoint.checkpoint.lifecycleId;
    if (used.has(id)) {
      continue;
    }
    if (!checkpointMatchesPreRunner(checkpoint.checkpoint.frontier, target)) {
      continue;
    }
    const predecessorsOk = checkpoint.checkpoint.predecessors.every((predecessor) => {
      if (predecessor.kind === "lane-transition-genesis") {
        return true;
      }
      return appliedTransitionIds.has(predecessor.lifecycleId);
    });
    if (!predecessorsOk) {
      continue;
    }
    used.add(id);
    return checkpoint;
  }
  return undefined;
}

/** Exported for standing verifier chain jumps. */
export function selectLaneCheckpointBridge(
  checkpoints: readonly LaneCheckpointSidecar[],
  usedLifecycleIds: ReadonlySet<string>,
  target: RunnerTotals,
  appliedTransitionIds: ReadonlySet<string>,
): LaneCheckpointSidecar | undefined {
  const used = new Set(usedLifecycleIds);
  return takeCheckpointBridge(checkpoints, used, target, appliedTransitionIds);
}
