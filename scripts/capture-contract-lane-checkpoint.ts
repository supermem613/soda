import { createHash } from "node:crypto";
import {
  existsSync,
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
  LANE_CHECKPOINT_TYPE,
  hashLaneCheckpoint,
  validateLaneCheckpoint,
  validateLaneTransition,
  validateLaneTransitionGenesis,
  type LaneCheckpointPredecessor,
  type LaneCheckpointSidecar,
  type LaneTransitionTotals,
} from "../test/contracts/dsl/laneTransition.js";

const OUTPUT_DIRECTORY = "test/contracts/dsl/lane-transitions";
const OUTPUT_SUFFIX = ".checkpoint.json";

export interface CaptureContractLaneCheckpointOptions {
  lifecycleId: string;
  output: string;
  predecessors: Array<{
    kind: "lane-transition-genesis" | "lane-transition";
    lifecycleId: string;
    path: string;
  }>;
  frontier: LaneTransitionTotals;
  raiseSum?: number;
  gapAttributionPath?: string;
  force?: boolean;
  root?: string;
}

export class CaptureLaneCheckpointError extends Error {
  readonly code: string;

  constructor(code: string, message: string) {
    super(`${code}: ${message}`);
    this.name = "CaptureLaneCheckpointError";
    this.code = code;
  }
}

function fail(code: string, message: string): never {
  throw new CaptureLaneCheckpointError(code, message);
}

function text(value: unknown, description: string): string {
  if (typeof value !== "string" || value.length === 0) {
    return fail("CAPTURE_LANE_CHECKPOINT_INPUT", `${description} must be a non-empty string`);
  }
  return value;
}

function identifier(value: unknown, description: string): string {
  const result = text(value, description);
  if (!/^[A-Za-z0-9][A-Za-z0-9._:-]*$/u.test(result)) {
    return fail("CAPTURE_LANE_CHECKPOINT_INPUT", `${description} must be an identifier`);
  }
  return result;
}

function safePath(value: unknown, description: string): string {
  try {
    return assertSafeRepoRelativePath(value, description);
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    return fail(
      "CAPTURE_LANE_CHECKPOINT_PATH",
      message.startsWith("CAPTURE_PATH: ")
        ? message.slice("CAPTURE_PATH: ".length)
        : message,
    );
  }
}

function nonNegativeInteger(value: unknown, description: string): number {
  if (typeof value !== "number" || !Number.isInteger(value) || value < 0) {
    return fail("CAPTURE_LANE_CHECKPOINT_INPUT", `${description} must be a non-negative integer`);
  }
  return value;
}

function outputPath(value: unknown, root: string): { relative: string; absolute: string } {
  const relative = safePath(value, "output path");
  if (!relative.startsWith(`${OUTPUT_DIRECTORY}/`) || !relative.endsWith(OUTPUT_SUFFIX)) {
    return fail(
      "CAPTURE_LANE_CHECKPOINT_PATH",
      `output path must be under ${OUTPUT_DIRECTORY} and end ${OUTPUT_SUFFIX}`,
    );
  }
  const absolute = resolveRepositoryPath(relative, root);
  if (existsSync(absolute) && !path.resolve(absolute).startsWith(path.resolve(root))) {
    return fail("CAPTURE_LANE_CHECKPOINT_PATH", "output path escapes repository root");
  }
  return { relative, absolute };
}

function sha256File(absolute: string): string {
  return createHash("sha256").update(readFileSync(absolute)).digest("hex");
}

function resolvePredecessor(
  entry: CaptureContractLaneCheckpointOptions["predecessors"][number],
  root: string,
): LaneCheckpointPredecessor {
  const kind = entry.kind;
  const lifecycleId = identifier(entry.lifecycleId, "predecessor lifecycleId");
  const relative = safePath(entry.path, "predecessor path");
  const absolute = resolveRepositoryPath(relative, root);
  if (!existsSync(absolute)) {
    return fail("CAPTURE_LANE_CHECKPOINT_PREDECESSOR", `missing predecessor ${relative}`);
  }
  if (kind === "lane-transition") {
    const sidecar = validateLaneTransition(JSON.parse(readFileSync(absolute, "utf8")));
    if (sidecar.transition.lifecycleId !== lifecycleId) {
      return fail(
        "CAPTURE_LANE_CHECKPOINT_PREDECESSOR",
        `predecessor lifecycleId ${lifecycleId} does not match ${sidecar.transition.lifecycleId}`,
      );
    }
    return {
      kind,
      lifecycleId,
      path: relative,
      sha256: sidecar.transition.capture.sha256,
    };
  }
  validateLaneTransitionGenesis(JSON.parse(readFileSync(absolute, "utf8")));
  return {
    kind,
    lifecycleId,
    path: relative,
    sha256: sha256File(absolute),
  };
}

export function captureContractLaneCheckpoint(
  options: CaptureContractLaneCheckpointOptions,
): LaneCheckpointSidecar {
  const root = realpathSync(options.root ?? getRepositoryRoot());
  const output = outputPath(options.output, root);
  if (existsSync(output.absolute) && options.force !== true) {
    return fail(
      "CAPTURE_LANE_CHECKPOINT_EXISTS",
      `${output.relative} exists; pass force to overwrite`,
    );
  }
  if (!Array.isArray(options.predecessors) || options.predecessors.length === 0) {
    return fail("CAPTURE_LANE_CHECKPOINT_INPUT", "predecessors must be a non-empty array");
  }
  const predecessors = options.predecessors.map((entry) => resolvePredecessor(entry, root));
  const frontier = {
    attributedSpawns: nonNegativeInteger(options.frontier.attributedSpawns, "frontier.attributedSpawns"),
    measuredSpawns: nonNegativeInteger(options.frontier.measuredSpawns, "frontier.measuredSpawns"),
    descendantSpawns: nonNegativeInteger(options.frontier.descendantSpawns, "frontier.descendantSpawns"),
    tests: nonNegativeInteger(options.frontier.tests, "frontier.tests"),
    files: nonNegativeInteger(options.frontier.files, "frontier.files"),
  };
  let gapAttribution: LaneCheckpointSidecar["checkpoint"]["gapAttribution"];
  if (options.gapAttributionPath) {
    const relative = safePath(options.gapAttributionPath, "gap attribution path");
    const absolute = resolveRepositoryPath(relative, root);
    if (!existsSync(absolute)) {
      return fail("CAPTURE_LANE_CHECKPOINT_GAP", `missing gap attribution ${relative}`);
    }
    gapAttribution = {
      path: relative,
      sha256: sha256File(absolute),
    };
  }
  const sidecar: LaneCheckpointSidecar = {
    schemaVersion: 1,
    generatedAt: new Date().toISOString(),
    checkpoint: {
      type: LANE_CHECKPOINT_TYPE,
      lifecycleId: identifier(options.lifecycleId, "lifecycle id"),
      capture: {
        path: output.relative,
        sha256: "0".repeat(64),
      },
      predecessors,
      frontier: {
        ...frontier,
        raiseSum: nonNegativeInteger(options.raiseSum ?? 0, "raiseSum"),
      },
      ...(gapAttribution ? { gapAttribution } : {}),
    },
  };
  sidecar.checkpoint.capture.sha256 = hashLaneCheckpoint(sidecar);
  const validated = validateLaneCheckpoint(sidecar);
  mkdirSync(path.dirname(output.absolute), { recursive: true });
  writeFileSync(output.absolute, `${JSON.stringify(validated, null, 2)}\n`, "utf8");
  return validated;
}

function readFlag(args: readonly string[], name: string): string | undefined {
  const index = args.indexOf(name);
  if (index === -1) {
    return undefined;
  }
  const value = args[index + 1];
  if (value === undefined || value.startsWith("--")) {
    return fail("CAPTURE_LANE_CHECKPOINT_INPUT", `${name} requires a value`);
  }
  return value;
}

function readRequired(args: readonly string[], name: string): string {
  const value = readFlag(args, name);
  if (value === undefined) {
    return fail("CAPTURE_LANE_CHECKPOINT_INPUT", `${name} is required`);
  }
  return value;
}

function parseArgs(args: readonly string[]): CaptureContractLaneCheckpointOptions {
  const predecessorsRaw = readRequired(args, "--predecessor");
  // kind:lifecycleId:path  (repeatable via comma)
  const predecessors: CaptureContractLaneCheckpointOptions["predecessors"] =
    predecessorsRaw.split(",").map((part) => {
      const [kindRaw, lifecycleId, ...pathParts] = part.split(":");
      if (
        (kindRaw !== "lane-transition" && kindRaw !== "lane-transition-genesis")
        || !lifecycleId
        || pathParts.length === 0
      ) {
        return fail(
          "CAPTURE_LANE_CHECKPOINT_INPUT",
          "--predecessor entries must be kind:lifecycleId:path",
        );
      }
      const predecessor: CaptureContractLaneCheckpointOptions["predecessors"][number] = {
        kind: kindRaw,
        lifecycleId,
        path: pathParts.join(":"),
      };
      return predecessor;
    });
  return {
    lifecycleId: readRequired(args, "--lifecycle-id"),
    output: readRequired(args, "--output"),
    predecessors,
    frontier: {
      attributedSpawns: Number(readRequired(args, "--attributed")),
      measuredSpawns: Number(readRequired(args, "--measured")),
      descendantSpawns: Number(readRequired(args, "--descendants")),
      tests: Number(readRequired(args, "--tests")),
      files: Number(readRequired(args, "--files")),
    },
    raiseSum: readFlag(args, "--raise-sum") === undefined
      ? 0
      : Number(readFlag(args, "--raise-sum")),
    gapAttributionPath: readFlag(args, "--gap-attribution"),
    force: args.includes("--force"),
  };
}

function main(args: readonly string[]): void {
  try {
    const result = captureContractLaneCheckpoint(parseArgs(args));
    console.log(JSON.stringify({
      output: result.checkpoint.capture.path,
      sha256: result.checkpoint.capture.sha256,
      frontier: result.checkpoint.frontier,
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
