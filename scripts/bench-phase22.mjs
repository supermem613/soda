#!/usr/bin/env node
import { createHash } from "node:crypto";
import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { cpus, platform, arch, release, version } from "node:os";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { performance } from "node:perf_hooks";
import {
  validateEvidenceRecord,
} from "./performance-evidence.mjs";
import {
  isObjectOrNull,
  isRuntimeNumber,
  isRuntimeString,
} from "./runtime-type.mjs";

export { validateEvidenceRecord };

const scriptDirectory = path.dirname(fileURLToPath(import.meta.url));
const repositoryRoot = path.resolve(scriptDirectory, "..");
const catalogPath = path.join(repositoryRoot, "bench", "phase22-probes.json");
const childMetricsPath = path.join(scriptDirectory, "bench-child-metrics.mjs");
const productCliPath = path.join(repositoryRoot, "dist", "bundle", "cli.js");
const statusSummaryPath = path.join(scriptDirectory, "bench-status-summary.mjs");
const childMetricsMarker = "PHASE22_CHILD_METRICS_JSON=";

export const PHASE22_CATALOG_SCHEMA_VERSION = 1;
export const CROSSOVER_THRESHOLD = 10000;
export const REQUIRED_PROBE_IDS = Object.freeze([
  "cold-version-startup",
  "cold-schema-startup",
  "cold-repository-status-startup",
  "large-worktree-status",
  "large-worktree-opened",
  "auto-discovery-crossover-below-10000",
  "auto-discovery-crossover-at-10000",
  "auto-discovery-crossover-above-10000",
  "streaming-large-blobs",
  "submit-lock-health",
  "remote-contention",
  "deep-history",
  "many-chunks",
  "undo-hygiene-cleanup",
]);

export const catalog = JSON.parse(readFileSync(catalogPath, "utf8"));

function isRecord(value) {
  return value !== null && isObjectOrNull(value) && !Array.isArray(value);
}

function requireString(value, field) {
  if (!isRuntimeString(value) || value.trim() === "") {
    throw new TypeError(`${field} must be a non-empty string`);
  }
  return value;
}

function requireArray(value, field) {
  if (!Array.isArray(value)) {
    throw new TypeError(`${field} must be an array`);
  }
  return value;
}

function requireRecord(value, field) {
  if (!isRecord(value)) {
    throw new TypeError(`${field} must be an object`);
  }
  return value;
}

function validateProbe(probe, acceptedLinkageIds, seenIds) {
  requireRecord(probe, "probe");
  requireString(probe.id, "probe.id");
  if (seenIds.has(probe.id)) {
    throw new TypeError(`probe.id must be unique: ${probe.id}`);
  }
  seenIds.add(probe.id);
  requireString(probe.name, `${probe.id}.name`);
  requireString(probe.family, `${probe.id}.family`);

  const linkage = requireRecord(probe.linkage, `${probe.id}.linkage`);
  const decisionIds = requireArray(linkage.decisionIds, `${probe.id}.linkage.decisionIds`);
  const invariantIds = requireArray(linkage.invariantIds, `${probe.id}.linkage.invariantIds`);
  if (decisionIds.length + invariantIds.length === 0) {
    throw new TypeError(`${probe.id}.linkage must link a decision or invariant`);
  }
  for (const id of [...decisionIds, ...invariantIds]) {
    requireString(id, `${probe.id}.linkage id`);
    if (!acceptedLinkageIds.has(id)) {
      throw new TypeError(`${probe.id}.linkage id is not accepted: ${id}`);
    }
  }

  const workload = requireRecord(probe.workload, `${probe.id}.workload`);
  for (const field of ["id", "description", "fixtureId"]) {
    requireString(workload[field], `${probe.id}.workload.${field}`);
  }
  requireArray(workload.fixtureIdentityInputs, `${probe.id}.workload.fixtureIdentityInputs`);
  requireArray(workload.requiredParameters, `${probe.id}.workload.requiredParameters`);
  requireArray(workload.scaleParameters, `${probe.id}.workload.scaleParameters`);
  for (const parameter of workload.requiredParameters) {
    requireString(parameter, `${probe.id}.workload.requiredParameters item`);
  }
  for (const parameter of workload.scaleParameters) {
    if (!workload.requiredParameters.includes(parameter)) {
      throw new TypeError(
        `${probe.id}.workload.scaleParameters must be caller-supplied required parameters`,
      );
    }
  }

  const oracle = requireRecord(probe.oracle, `${probe.id}.oracle`);
  requireString(oracle.correctness, `${probe.id}.oracle.correctness`);
  requireString(oracle.recovery, `${probe.id}.oracle.recovery`);
  const metrics = requireArray(probe.metrics, `${probe.id}.metrics`);
  if (metrics.length === 0) {
    throw new TypeError(`${probe.id}.metrics must not be empty`);
  }
  for (const metric of metrics) {
    requireRecord(metric, `${probe.id}.metrics item`);
    requireString(metric.name, `${probe.id}.metric.name`);
    requireString(metric.definition, `${probe.id}.metric.definition`);
    requireString(metric.unit, `${probe.id}.metric.unit`);
  }

  const artifact = requireRecord(probe.expectedArtifact, `${probe.id}.expectedArtifact`);
  requireString(artifact.type, `${probe.id}.expectedArtifact.type`);
  requireString(artifact.identity, `${probe.id}.expectedArtifact.identity`);
  const ownership = requireRecord(probe.ownership, `${probe.id}.ownership`);
  requireString(ownership.owner, `${probe.id}.ownership.owner`);
  requireString(ownership.exceptionAuthority, `${probe.id}.ownership.exceptionAuthority`);
  const limit = requireRecord(probe.limit, `${probe.id}.limit`);
  if (limit.provenance !== "unknown") {
    throw new TypeError(`${probe.id}.limit.provenance must remain unknown`);
  }
  requireString(limit.source, `${probe.id}.limit.source`);
  requireString(limit.reason, `${probe.id}.limit.reason`);
  if (probe.enforcementLane !== "scheduled-characterization") {
    throw new TypeError(`${probe.id}.enforcementLane must be scheduled-characterization`);
  }
  if (probe.promotion?.requiredCi !== false) {
    throw new TypeError(`${probe.id} cannot be promoted to required CI`);
  }

  if (probe.family === "auto-discovery-crossover") {
    const crossover = requireRecord(probe.workload.crossover, `${probe.id}.workload.crossover`);
    if (crossover.threshold !== CROSSOVER_THRESHOLD) {
      throw new TypeError(`${probe.id} must use the 10,000-path crossover`);
    }
    if (!["below", "at", "above"].includes(crossover.relationship)) {
      throw new TypeError(`${probe.id} has an invalid crossover relationship`);
    }
  }
}

export function validateCatalog(value = catalog) {
  const checked = requireRecord(value, "catalog");
  if (checked.schemaVersion !== PHASE22_CATALOG_SCHEMA_VERSION) {
    throw new TypeError(`catalog.schemaVersion must equal ${PHASE22_CATALOG_SCHEMA_VERSION}`);
  }
  requireString(checked.catalogId, "catalog.catalogId");
  requireString(checked.phaseId, "catalog.phaseId");
  if (checked.mode !== "scheduled-characterization") {
    throw new TypeError("catalog.mode must be scheduled-characterization");
  }
  if (checked.enforcementLane !== "scheduled-characterization") {
    throw new TypeError("catalog.enforcementLane must be scheduled-characterization");
  }
  const acceptedLinkageIds = new Set(
    requireArray(checked.acceptedLinkageIds, "catalog.acceptedLinkageIds"),
  );
  for (const id of acceptedLinkageIds) {
    requireString(id, "catalog.acceptedLinkageIds item");
  }
  const limit = requireRecord(checked.limit, "catalog.limit");
  if (limit.provenance !== "unknown") {
    throw new TypeError("catalog.limit.provenance must remain unknown");
  }
  requireString(limit.source, "catalog.limit.source");
  requireString(limit.reason, "catalog.limit.reason");
  const promotion = requireRecord(checked.promotion, "catalog.promotion");
  if (promotion.requiredCi !== false) {
    throw new TypeError("catalog.promotion.requiredCi must be false");
  }

  const probes = requireArray(checked.probes, "catalog.probes");
  const seenIds = new Set();
  for (const probe of probes) {
    validateProbe(probe, acceptedLinkageIds, seenIds);
  }
  const requiredIds = new Set(REQUIRED_PROBE_IDS);
  for (const id of requiredIds) {
    if (!seenIds.has(id)) {
      throw new TypeError(`catalog.probes is missing ${id}`);
    }
  }
  if (seenIds.size !== requiredIds.size) {
    throw new TypeError("catalog.probes contains an unexpected probe");
  }

  const crossoverRelationships = new Set(
    probes
      .filter((probe) => probe.family === "auto-discovery-crossover")
      .map((probe) => probe.workload.crossover.relationship),
  );
  for (const relationship of ["below", "at", "above"]) {
    if (!crossoverRelationships.has(relationship)) {
      throw new TypeError(`catalog is missing crossover relationship ${relationship}`);
    }
  }
  return checked;
}

validateCatalog(catalog);

function canonicalize(value) {
  if (Array.isArray(value)) {
    return value.map((item) => canonicalize(item));
  }
  if (isRecord(value)) {
    return Object.fromEntries(
      Object.keys(value)
        .sort()
        .map((key) => [key, canonicalize(value[key])]),
    );
  }
  return value;
}

export function fixtureHash(identityInputs) {
  const canonical = JSON.stringify(canonicalize(identityInputs));
  return `sha256:${createHash("sha256").update(canonical, "utf8").digest("hex")}`;
}

export const hashFixture = fixtureHash;
export const hashFixtureIdentity = fixtureHash;

function commandIdentity(executable, args) {
  const result = spawnSync(executable, args, {
    cwd: repositoryRoot,
    encoding: "utf8",
    stdio: ["ignore", "pipe", "ignore"],
    shell: false,
  });
  if (result.error || result.status !== 0) {
    return "unavailable";
  }
  const output = String(result.stdout ?? "").trim();
  return output || "unavailable";
}

export function environmentMetadata({ cacheMode = "unspecified", cwd = repositoryRoot } = {}) {
  const cpu = cpus()[0]?.model || "unavailable";
  const commitResult = spawnSync("git", ["rev-parse", "HEAD"], {
    cwd,
    encoding: "utf8",
    stdio: ["ignore", "pipe", "ignore"],
    shell: false,
  });
  const commit =
    !commitResult.error && commitResult.status === 0
      ? String(commitResult.stdout).trim() || "unavailable"
      : "unavailable";
  return {
    commit,
    platform: platform(),
    arch: arch(),
    cpu,
    osRelease: release(),
    osVersion: version(),
    node: process.version,
    rustToolchain: commandIdentity("rustc", ["--version"]),
    rust: commandIdentity("rustc", ["--version"]),
    cacheMode: requireString(String(cacheMode), "cacheMode"),
  };
}

export const collectEnvironmentMetadata = environmentMetadata;

export function parseChildMetricsMarker(stderr) {
  const lines = String(stderr ?? "")
    .split(/\r?\n/)
    .filter((line) => line.startsWith(childMetricsMarker));
  if (lines.length === 0) {
    return null;
  }
  if (lines.length !== 1) {
    throw new TypeError("child metrics output contained more than one marker");
  }
  const payload = lines[0].slice(childMetricsMarker.length);
  let parsed;
  try {
    parsed = JSON.parse(payload);
  } catch (error) {
    throw new TypeError(`invalid child metrics marker: ${error.message}`);
  }
  if (!isRecord(parsed) || !Number.isFinite(parsed.maxRSS) || !isRecord(parsed.memoryUsage)) {
    throw new TypeError("child metrics marker has an invalid shape");
  }
  for (const [field, value] of Object.entries(parsed.memoryUsage)) {
    if (!Number.isFinite(value)) {
      throw new TypeError(`child metrics marker memoryUsage.${field} is invalid`);
    }
  }
  return parsed;
}

export const parseChildMetricMarker = parseChildMetricsMarker;

function numericParameter(params, name) {
  const value = params[name];
  if (value === undefined || value === null || String(value).trim() === "") {
    throw new TypeError(`missing required workload parameter: ${name}`);
  }
  const parsed = Number(value);
  if (!Number.isSafeInteger(parsed) || parsed < 1) {
    throw new TypeError(`workload parameter ${name} must be a positive integer`);
  }
  return parsed;
}

export function requireWorkloadParameters(probe, params = {}) {
  requireRecord(params, "parameters");
  for (const name of probe.workload.requiredParameters) {
    if (params[name] === undefined || params[name] === null || String(params[name]).trim() === "") {
      throw new TypeError(`missing required workload parameter: ${name}`);
    }
  }
  for (const name of probe.workload.scaleParameters) {
    numericParameter(params, name);
  }
  if (probe.workload.crossover) {
    const count = numericParameter(params, "pathCount");
    const threshold = probe.workload.crossover.threshold;
    const relationship = probe.workload.crossover.relationship;
    if (
      (relationship === "below" && !(count < threshold)) ||
      (relationship === "at" && count !== threshold) ||
      (relationship === "above" && !(count > threshold))
    ) {
      throw new TypeError(
        `pathCount must be ${relationship} ${threshold} for ${probe.id}`,
      );
    }
  }
  return params;
}

function findProbe(probeOrId) {
  const probe = isRuntimeString(probeOrId)
    ? catalog.probes.find((candidate) => candidate.id === probeOrId)
    : probeOrId;
  if (!probe) {
    throw new TypeError(`unknown Phase 22 probe: ${probeOrId}`);
  }
  return probe;
}

function nodeCommand(args, cwd) {
  return {
    executable: process.execPath,
    args,
    cwd,
  };
}

export function buildDirectArgv(probeOrId, params = {}) {
  const probe = findProbe(probeOrId);
  requireWorkloadParameters(probe, params);
  const cwd = params.cwd || params.fixtureRoot || repositoryRoot;
  switch (probe.id) {
    case "large-worktree-status":
    case "large-worktree-opened": {
      const command = probe.id.endsWith("opened") ? "opened" : "status-summary";
      return nodeCommand(
        [
          statusSummaryPath,
          "--command",
          command,
          "--json",
          "--files",
          String(numericParameter(params, "files")),
        ],
        cwd,
      );
    }
    case "cold-version-startup":
      return nodeCommand([productCliPath, "--version"], cwd);
    case "cold-schema-startup":
      return nodeCommand([productCliPath, "schema"], cwd);
    case "cold-repository-status-startup":
      return nodeCommand([productCliPath, "status", "--json"], cwd);
    case "auto-discovery-crossover-below-10000":
    case "auto-discovery-crossover-at-10000":
    case "auto-discovery-crossover-above-10000":
      return nodeCommand(
        [productCliPath, "status", "--json", "--path-count", String(numericParameter(params, "pathCount"))],
        cwd,
      );
    case "streaming-large-blobs":
      return nodeCommand(
        [productCliPath, "blob", "--stream", "--bytes", String(numericParameter(params, "blobBytes"))],
        cwd,
      );
    case "submit-lock-health":
      return nodeCommand(
        [productCliPath, "submit", "--lock-cycles", String(numericParameter(params, "lockCycles"))],
        cwd,
      );
    case "remote-contention":
      return nodeCommand(
        [
          productCliPath,
          "remote",
          "--contention-workers",
          String(numericParameter(params, "contentionWorkers")),
        ],
        cwd,
      );
    case "deep-history":
      return nodeCommand(
        [productCliPath, "history", "--depth", String(numericParameter(params, "historyDepth"))],
        cwd,
      );
    case "many-chunks":
      return nodeCommand(
        [productCliPath, "status", "--json", "--chunk-count", String(numericParameter(params, "chunkCount"))],
        cwd,
      );
    case "undo-hygiene-cleanup":
      return nodeCommand([productCliPath, "undo", "--cleanup"], cwd);
    default:
      throw new TypeError(`no direct argv adapter for ${probe.id}`);
  }
}

export const buildProbeArgv = buildDirectArgv;
export const directArgvForProbe = buildDirectArgv;

function addChildMetricsPreload(command) {
  if (path.resolve(command.executable) !== path.resolve(process.execPath)) {
    return command;
  }
  return {
    ...command,
    args: ["--import", childMetricsPath, ...command.args],
  };
}

function runDirect(command) {
  const startedAt = performance.now();
  const childCommand = addChildMetricsPreload(command);
  const result = spawnSync(childCommand.executable, childCommand.args, {
    cwd: childCommand.cwd,
    encoding: "utf8",
    stdio: ["ignore", "pipe", "pipe"],
    shell: false,
  });
  const wallTimeMs = Number((performance.now() - startedAt).toFixed(3));
  if (result.error) {
    throw new Error(`probe process failed to start: ${result.error.message}`);
  }
  return {
    status: result.status ?? 1,
    signal: result.signal ?? null,
    stdout: String(result.stdout ?? ""),
    stderr: String(result.stderr ?? ""),
    wallTimeMs,
  };
}

export function rawObservation({
  observationId,
  capturedAt = new Date().toISOString(),
  metrics = {},
  result = "inconclusive: metric collection was not attempted",
} = {}) {
  requireString(observationId, "observationId");
  requireString(capturedAt, "capturedAt");
  const normalizedMetrics = { ...metrics };
  if (Object.keys(normalizedMetrics).length === 0) {
    normalizedMetrics.collection = "inconclusive";
  }
  for (const [name, value] of Object.entries(normalizedMetrics)) {
    if (!isRuntimeNumber(value) && !isRuntimeString(value)) {
      throw new TypeError(`raw observation metric ${name} must be a number or string`);
    }
  }
  requireString(result, "result");
  return {
    observationId,
    capturedAt,
    metrics: normalizedMetrics,
    result,
  };
}

export const createRawObservation = rawObservation;
export const assembleRawObservation = rawObservation;

function artifactIdentity(probe, output) {
  return {
    artifactId: `${probe.id}-${fixtureHash(output).slice("sha256:".length, "sha256:".length + 16)}`,
    identity: `raw-output:${fixtureHash(output)}`,
  };
}

export function assembleEvidenceRecord({
  probe: probeInput,
  parameters = {},
  fixtureHash: suppliedFixtureHash,
  environment = environmentMetadata(),
  rawObservations: suppliedRawObservations,
  rawObservation: suppliedRawObservation,
  artifact,
  evidenceId,
} = {}) {
  const probe = findProbe(probeInput);
  requireWorkloadParameters(probe, parameters);
  const observations = suppliedRawObservations ||
    (suppliedRawObservation ? [suppliedRawObservation] : []);
  if (!Array.isArray(observations) || observations.length === 0) {
    throw new TypeError("rawObservations must contain at least one observation");
  }
  const fixtureIdentity = {
    fixtureId: probe.workload.fixtureId,
    identityInputs: probe.workload.fixtureIdentityInputs,
    parameters,
  };
  const fixtureId = String(parameters.fixtureId || probe.workload.fixtureId);
  const record = {
    schemaVersion: 1,
    evidenceId: evidenceId || `phase22-${probe.id}-${fixtureHash(fixtureIdentity).slice(-16)}`,
    linkage: probe.linkage,
    workload: {
      id: probe.workload.id,
      description: probe.workload.description,
      fixtureId,
      fixtureHash: suppliedFixtureHash || fixtureHash(fixtureIdentity),
    },
    oracle: probe.oracle,
    metrics: probe.metrics,
    environment: {
      ...environment,
      cacheMode: String(environment.cacheMode || parameters.cacheMode || "unspecified"),
    },
    rawObservations: observations,
    distribution: {
      method: "scheduled-characterization-single-observation",
      summary: "Distribution is not characterized by this scheduled probe.",
      sampleCount: observations.length,
      confidence: "inconclusive until repeated characterization",
    },
    limit: {
      provenance: "unknown",
      source: probe.limit.source,
      reason: probe.limit.reason,
    },
    enforcementLane: "scheduled-characterization",
    instrumentation: {
      overhead: {
        status: "unknown",
      },
      knownRegressionSensitivity: {
        controlled: false,
        detection: "Not a required-CI regression detector.",
        workload: probe.workload.id,
      },
    },
    artifact: artifact || {
      artifactId: probe.expectedArtifact.identity,
      identity: probe.expectedArtifact.identity,
    },
    ownership: probe.ownership,
    promotionRules: {
      promoteToRequiredCi: "Requires a later accepted decision, measured overhead, and ratified limits.",
      dePromote: "Keep scheduled-only if evidence remains inconclusive or the workload changes.",
    },
    recalibrationOrRollbackTrigger: {
      recalibrate: "Fixture, toolchain, repository shape, or decision linkage changes.",
      rollback: "Correctness or recovery oracle fails, or raw evidence cannot be reproduced.",
    },
  };
  return validateEvidenceRecord(record);
}

export const evidenceRecord = assembleEvidenceRecord;
export const buildEvidenceRecord = assembleEvidenceRecord;

export function runSelectedProbe(probeOrId, parameters = {}) {
  const probe = findProbe(probeOrId);
  requireWorkloadParameters(probe, parameters);
  const command = buildDirectArgv(probe, parameters);
  const execution = runDirect(command);
  const childMetrics = parseChildMetricsMarker(execution.stderr);
  const correctness = execution.status === 0 ? "passed" : "failed";
  const collectionResult = childMetrics
    ? correctness
    : "inconclusive: child metrics marker was not emitted";
  const observation = rawObservation({
    observationId: `${probe.id}-${Date.now()}`,
    metrics: {
      wallTimeMs: execution.wallTimeMs,
      childMaxRSS: childMetrics?.maxRSS ?? "inconclusive",
      childHeapUsedBytes: childMetrics?.memoryUsage?.heapUsed ?? "inconclusive",
      childExternalBytes: childMetrics?.memoryUsage?.external ?? "inconclusive",
    },
    result: collectionResult,
  });
  const output = {
    stdout: execution.stdout,
    stderr: execution.stderr,
  };
  const environment = environmentMetadata({
    cacheMode: parameters.cacheMode || "unspecified",
    cwd: command.cwd,
  });
  const evidence = assembleEvidenceRecord({
    probe,
    parameters,
    environment,
    rawObservation: observation,
    artifact: artifactIdentity(probe, output),
  });
  return {
    probeId: probe.id,
    command: {
      executable: command.executable,
      args: command.args,
      cwd: command.cwd,
    },
    correctness,
    collectionResult,
    childMetrics,
    evidence,
  };
}

function parseCliArgs(argv) {
  const options = { params: {} };
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index];
    if (arg === "--list") {
      options.list = true;
    } else if (arg === "--probe") {
      options.probe = argv[++index];
    } else if (arg === "--param") {
      const assignment = argv[++index];
      const separator = assignment?.indexOf("=");
      if (!assignment || separator < 1) {
        throw new TypeError("--param requires name=value");
      }
      options.params[assignment.slice(0, separator)] = assignment.slice(separator + 1);
    } else if (arg === "--cache-mode") {
      options.params.cacheMode = argv[++index];
      if (!options.params.cacheMode) {
        throw new TypeError("--cache-mode requires a value");
      }
    } else if (arg === "--cwd") {
      options.params.cwd = argv[++index];
      if (!options.params.cwd) {
        throw new TypeError("--cwd requires a value");
      }
    } else {
      throw new TypeError(`unknown argument: ${arg}`);
    }
  }
  if (options.list && options.probe) {
    throw new TypeError("--list and --probe are mutually exclusive");
  }
  if (!options.list && !options.probe) {
    throw new TypeError("one of --list or --probe is required");
  }
  return options;
}

export function main(argv = process.argv.slice(2), output = console.log, error = console.error) {
  try {
    const options = parseCliArgs(argv);
    if (options.list) {
      output(JSON.stringify(catalog.probes.map((probe) => ({
        id: probe.id,
        name: probe.name,
        family: probe.family,
        mode: probe.enforcementLane,
      }))));
      return 0;
    }
    const result = runSelectedProbe(options.probe, options.params);
    output(JSON.stringify(result));
    return 0;
  } catch (cause) {
    error(cause instanceof Error ? cause.message : String(cause));
    return 1;
  }
}

if (process.argv[1] && pathToFileURL(path.resolve(process.argv[1])).href === import.meta.url) {
  process.exitCode = main();
}
