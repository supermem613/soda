export const EVIDENCE_SCHEMA_VERSION = 1;
export const PHASE_ADMISSION_SCHEMA_VERSION = 1;

import {
  isObjectOrNull,
  isRuntimeBoolean,
  isRuntimeNumber,
  isRuntimeString,
} from "./runtime-type.mjs";

export const LIMIT_PROVENANCE = Object.freeze([
  "measured",
  "provisional",
  "inherited",
  "unknown",
]);

export const ENFORCEMENT_LANES = Object.freeze([
  "required-ci",
  "scheduled-characterization",
  "none",
]);

const PHASES = Object.freeze([23, 24, 25, 26, 27, 28, 29]);

export class PerformanceEvidenceValidationError extends Error {
  constructor(field, message) {
    super(`${field}: ${message}`);
    this.name = "PerformanceEvidenceValidationError";
    this.field = field;
  }
}

function fail(field, message) {
  throw new PerformanceEvidenceValidationError(field, message);
}

function isRecord(value) {
  return value !== null && isObjectOrNull(value) && !Array.isArray(value);
}

function requireRecord(value, field) {
  if (!isRecord(value)) {
    fail(field, "must be an object");
  }
  return value;
}

function requireString(value, field) {
  if (!isRuntimeString(value) || value.trim().length === 0) {
    fail(field, "must be a non-empty string");
  }
  return value;
}

function requireBoolean(value, field) {
  if (!isRuntimeBoolean(value)) {
    fail(field, "must be a boolean");
  }
  return value;
}

function requireInteger(value, field) {
  if (!Number.isInteger(value)) {
    fail(field, "must be an integer");
  }
  return value;
}

function requireNonEmptyArray(value, field) {
  if (!Array.isArray(value) || value.length === 0) {
    fail(field, "must be a non-empty array");
  }
  return value;
}

function requireStringArray(value, field) {
  const array = requireNonEmptyArray(value, field);
  array.forEach((item, index) => requireString(item, `${field}[${index}]`));
  return array;
}

function requireOneOf(value, field, allowed) {
  requireString(value, field);
  if (!allowed.includes(value)) {
    fail(field, `must be one of ${allowed.join(", ")}`);
  }
  return value;
}

function requireKnownKeys(value, field, keys) {
  for (const key of Object.keys(value)) {
    if (!keys.includes(key)) {
      fail(`${field}.${key}`, "is not a recognized field");
    }
  }
}

function validateLinkage(value) {
  const linkage = requireRecord(value, "linkage");
  requireKnownKeys(linkage, "linkage", ["decisionIds", "invariantIds"]);
  const decisionIds = linkage.decisionIds ?? [];
  const invariantIds = linkage.invariantIds ?? [];
  if (!Array.isArray(decisionIds) || !Array.isArray(invariantIds)) {
    fail("linkage", "decisionIds and invariantIds must be arrays");
  }
  decisionIds.forEach((id, index) => requireString(id, `linkage.decisionIds[${index}]`));
  invariantIds.forEach((id, index) => requireString(id, `linkage.invariantIds[${index}]`));
  if (decisionIds.length === 0 && invariantIds.length === 0) {
    fail("linkage", "must contain at least one decisionId or invariantId");
  }
  return linkage;
}

function validateWorkload(value) {
  const workload = requireRecord(value, "workload");
  requireKnownKeys(workload, "workload", [
    "id",
    "description",
    "fixtureId",
    "fixtureHash",
  ]);
  requireString(workload.id, "workload.id");
  requireString(workload.description, "workload.description");
  requireString(workload.fixtureId, "workload.fixtureId");
  requireString(workload.fixtureHash, "workload.fixtureHash");
  return workload;
}

function validateOracle(value) {
  const oracle = requireRecord(value, "oracle");
  requireKnownKeys(oracle, "oracle", ["correctness", "recovery"]);
  requireString(oracle.correctness, "oracle.correctness");
  requireString(oracle.recovery, "oracle.recovery");
  return oracle;
}

function validateMetrics(value) {
  const metrics = requireNonEmptyArray(value, "metrics");
  metrics.forEach((metric, index) => {
    const field = `metrics[${index}]`;
    requireRecord(metric, field);
    requireKnownKeys(metric, field, ["name", "definition", "unit", "aggregation"]);
    requireString(metric.name, `${field}.name`);
    requireString(metric.definition, `${field}.definition`);
    requireString(metric.unit, `${field}.unit`);
    if (metric.aggregation !== undefined) {
      requireString(metric.aggregation, `${field}.aggregation`);
    }
  });
  return metrics;
}

function validateEnvironment(value) {
  const environment = requireRecord(value, "environment");
  if (Object.keys(environment).length === 0) {
    fail("environment", "must contain environment metadata");
  }
  for (const [key, metadata] of Object.entries(environment)) {
    requireString(metadata, `environment.${key}`);
  }
  return environment;
}

function validateRawObservations(value) {
  const observations = requireNonEmptyArray(value, "rawObservations");
  observations.forEach((observation, index) => {
    const field = `rawObservations[${index}]`;
    requireRecord(observation, field);
    requireKnownKeys(observation, field, ["observationId", "capturedAt", "metrics", "result"]);
    requireString(observation.observationId, `${field}.observationId`);
    requireString(observation.capturedAt, `${field}.capturedAt`);
    const metrics = requireRecord(observation.metrics, `${field}.metrics`);
    if (Object.keys(metrics).length === 0) {
      fail(`${field}.metrics`, "must contain raw metric observations");
    }
    for (const [metric, reading] of Object.entries(metrics)) {
      if (!isRuntimeNumber(reading) && !isRuntimeString(reading)) {
        fail(`${field}.metrics.${metric}`, "must be a number or string observation");
      }
    }
    if (observation.result !== undefined) {
      requireString(observation.result, `${field}.result`);
    }
  });
  return observations;
}

function validateDistribution(value) {
  const distribution = requireRecord(value, "distribution");
  requireKnownKeys(distribution, "distribution", [
    "method",
    "summary",
    "sampleCount",
    "confidence",
  ]);
  requireString(distribution.method, "distribution.method");
  requireString(distribution.summary, "distribution.summary");
  requireInteger(distribution.sampleCount, "distribution.sampleCount");
  if (distribution.sampleCount < 1) {
    fail("distribution.sampleCount", "must be positive");
  }
  requireString(distribution.confidence, "distribution.confidence");
  return distribution;
}

function validateLimit(value) {
  const limit = requireRecord(value, "limit");
  requireKnownKeys(limit, "limit", ["provenance", "source", "ratified", "reason"]);
  requireOneOf(limit.provenance, "limit.provenance", LIMIT_PROVENANCE);
  requireString(limit.source, "limit.source");
  if (limit.provenance === "unknown") {
    requireString(limit.reason, "limit.reason");
  } else if (limit.ratified !== undefined) {
    requireBoolean(limit.ratified, "limit.ratified");
  }
  if (limit.provenance === "provisional" && limit.ratified === true) {
    requireString(limit.source, "limit.source");
  }
  return limit;
}

function validateInstrumentation(value) {
  const instrumentation = requireRecord(value, "instrumentation");
  requireKnownKeys(instrumentation, "instrumentation", [
    "overhead",
    "knownRegressionSensitivity",
  ]);

  const overhead = requireRecord(instrumentation.overhead, "instrumentation.overhead");
  requireKnownKeys(overhead, "instrumentation.overhead", ["status", "method", "result"]);
  requireOneOf(overhead.status, "instrumentation.overhead.status", [
    "measured",
    "unmeasured",
    "unknown",
  ]);
  if (overhead.status === "measured") {
    requireString(overhead.method, "instrumentation.overhead.method");
    requireString(overhead.result, "instrumentation.overhead.result");
  }

  const sensitivity = requireRecord(
    instrumentation.knownRegressionSensitivity,
    "instrumentation.knownRegressionSensitivity",
  );
  requireKnownKeys(sensitivity, "instrumentation.knownRegressionSensitivity", [
    "controlled",
    "detection",
    "workload",
  ]);
  requireBoolean(sensitivity.controlled, "instrumentation.knownRegressionSensitivity.controlled");
  requireString(sensitivity.detection, "instrumentation.knownRegressionSensitivity.detection");
  requireString(sensitivity.workload, "instrumentation.knownRegressionSensitivity.workload");
  return instrumentation;
}

function validateArtifact(value) {
  const artifact = requireRecord(value, "artifact");
  requireKnownKeys(artifact, "artifact", ["artifactId", "identity"]);
  requireString(artifact.artifactId, "artifact.artifactId");
  requireString(artifact.identity, "artifact.identity");
  return artifact;
}

function validateOwnership(value) {
  const ownership = requireRecord(value, "ownership");
  requireKnownKeys(ownership, "ownership", ["owner", "exceptionAuthority"]);
  requireString(ownership.owner, "ownership.owner");
  requireString(ownership.exceptionAuthority, "ownership.exceptionAuthority");
  return ownership;
}

function validatePromotionRules(value) {
  const rules = requireRecord(value, "promotionRules");
  requireKnownKeys(rules, "promotionRules", ["promoteToRequiredCi", "dePromote"]);
  requireString(rules.promoteToRequiredCi, "promotionRules.promoteToRequiredCi");
  requireString(rules.dePromote, "promotionRules.dePromote");
  return rules;
}

function validateTrigger(value) {
  const trigger = requireRecord(value, "recalibrationOrRollbackTrigger");
  requireKnownKeys(trigger, "recalibrationOrRollbackTrigger", [
    "recalibrate",
    "rollback",
  ]);
  requireString(trigger.recalibrate, "recalibrationOrRollbackTrigger.recalibrate");
  requireString(trigger.rollback, "recalibrationOrRollbackTrigger.rollback");
  return trigger;
}

export function validateEvidenceRecord(value) {
  const evidence = requireRecord(value, "evidence");
  requireKnownKeys(evidence, "evidence", [
    "schemaVersion",
    "evidenceId",
    "linkage",
    "workload",
    "oracle",
    "metrics",
    "environment",
    "rawObservations",
    "distribution",
    "limit",
    "enforcementLane",
    "instrumentation",
    "artifact",
    "ownership",
    "promotionRules",
    "recalibrationOrRollbackTrigger",
  ]);
  if (evidence.schemaVersion !== EVIDENCE_SCHEMA_VERSION) {
    fail("schemaVersion", `must equal ${EVIDENCE_SCHEMA_VERSION}`);
  }
  requireString(evidence.evidenceId, "evidenceId");
  validateLinkage(evidence.linkage);
  validateWorkload(evidence.workload);
  validateOracle(evidence.oracle);
  validateMetrics(evidence.metrics);
  validateEnvironment(evidence.environment);
  validateRawObservations(evidence.rawObservations);
  validateDistribution(evidence.distribution);
  validateLimit(evidence.limit);
  requireOneOf(evidence.enforcementLane, "enforcementLane", ENFORCEMENT_LANES);
  validateInstrumentation(evidence.instrumentation);
  validateArtifact(evidence.artifact);
  validateOwnership(evidence.ownership);
  validatePromotionRules(evidence.promotionRules);
  validateTrigger(evidence.recalibrationOrRollbackTrigger);
  return evidence;
}

export function assertEvidenceRecord(value) {
  return validateEvidenceRecord(value);
}

export function assertRequiredCiPromotion(value) {
  const evidence = validateEvidenceRecord(value);
  if (evidence.linkage.decisionIds.length === 0 && evidence.linkage.invariantIds.length === 0) {
    fail("linkage", "required-CI promotion needs a decisionId or invariantId");
  }
  if (evidence.limit.provenance === "unknown") {
    fail("limit.provenance", "required-CI promotion cannot use unknown limits");
  }
  if (evidence.limit.provenance === "provisional" && evidence.limit.ratified !== true) {
    fail("limit.ratified", "provisional limits must be ratified before required-CI promotion");
  }
  if (evidence.instrumentation.overhead.status !== "measured") {
    fail(
      "instrumentation.overhead.status",
      "required-CI promotion needs measured instrumentation overhead",
    );
  }
  if (evidence.instrumentation.knownRegressionSensitivity.controlled !== true) {
    fail(
      "instrumentation.knownRegressionSensitivity.controlled",
      "required-CI promotion needs controlled known-regression detection",
    );
  }
  return evidence;
}

export function canPromoteToRequiredCi(value) {
  try {
    assertRequiredCiPromotion(value);
    return true;
  } catch (error) {
    if (error instanceof PerformanceEvidenceValidationError) {
      return false;
    }
    throw error;
  }
}

function validateAdmissionDecision(value, field) {
  const decision = requireRecord(value, field);
  requireKnownKeys(decision, field, [
    "decisionId",
    "summary",
    "status",
    "unknownEvidence",
    "evidenceIds",
    "policyArtifacts",
    "blocker",
  ]);
  requireString(decision.decisionId, `${field}.decisionId`);
  requireString(decision.summary, `${field}.summary`);
  if (decision.status !== "blocked") {
    fail(`${field}.status`, "must remain blocked until the listed requirements resolve");
  }
  requireBoolean(decision.unknownEvidence, `${field}.unknownEvidence`);
  if (!decision.unknownEvidence) {
    fail(`${field}.unknownEvidence`, "must be true for an unresolved admission decision");
  }
  const evidenceIds = decision.evidenceIds ?? [];
  const policyArtifacts = decision.policyArtifacts ?? [];
  if (!Array.isArray(evidenceIds) || !Array.isArray(policyArtifacts)) {
    fail(field, "evidenceIds and policyArtifacts must be arrays");
  }
  evidenceIds.forEach((id, index) => requireString(id, `${field}.evidenceIds[${index}]`));
  policyArtifacts.forEach((id, index) => requireString(id, `${field}.policyArtifacts[${index}]`));
  if (evidenceIds.length === 0 && policyArtifacts.length === 0) {
    fail(field, "must name evidenceIds or policyArtifacts");
  }
  requireString(decision.blocker, `${field}.blocker`);
  return decision;
}

export function validatePhaseAdmissionEntry(value) {
  const entry = requireRecord(value, "phase");
  requireKnownKeys(entry, "phase", ["phase", "phaseId", "decisions"]);
  const phase = requireInteger(entry.phase, "phase.phase");
  if (!PHASES.includes(phase)) {
    fail("phase.phase", `must be one of ${PHASES.join(", ")}`);
  }
  requireString(entry.phaseId, "phase.phaseId");
  const decisions = requireNonEmptyArray(entry.decisions, "phase.decisions");
  decisions.forEach((decision, index) =>
    validateAdmissionDecision(decision, `phase.decisions[${index}]`),
  );
  return entry;
}

export function validatePhaseAdmissionMap(value) {
  const map = requireRecord(value, "phaseAdmission");
  requireKnownKeys(map, "phaseAdmission", [
    "schemaVersion",
    "mapId",
    "admissionRule",
    "acceptedPorOrder",
    "phases",
  ]);
  if (map.schemaVersion !== PHASE_ADMISSION_SCHEMA_VERSION) {
    fail("phaseAdmission.schemaVersion", `must equal ${PHASE_ADMISSION_SCHEMA_VERSION}`);
  }
  requireString(map.mapId, "phaseAdmission.mapId");
  requireString(map.admissionRule, "phaseAdmission.admissionRule");
  const order = requireStringArray(map.acceptedPorOrder, "phaseAdmission.acceptedPorOrder");
  const phases = requireNonEmptyArray(map.phases, "phaseAdmission.phases");
  if (phases.length !== PHASES.length) {
    fail("phaseAdmission.phases", `must contain exactly ${PHASES.length} phases`);
  }

  const seenPhases = new Set();
  const seenDecisions = new Set();
  phases.forEach((entry, index) => {
    validatePhaseAdmissionEntry(entry);
    if (seenPhases.has(entry.phase)) {
      fail(`phaseAdmission.phases[${index}].phase`, "must be unique");
    }
    seenPhases.add(entry.phase);
    entry.decisions.forEach((decision, decisionIndex) => {
      if (seenDecisions.has(decision.decisionId)) {
        fail(
          `phaseAdmission.phases[${index}].decisions[${decisionIndex}].decisionId`,
          "must be unique",
        );
      }
      seenDecisions.add(decision.decisionId);
      if (!order.includes(decision.decisionId)) {
        fail(
          `phaseAdmission.phases[${index}].decisions[${decisionIndex}].decisionId`,
          "must appear in acceptedPorOrder",
        );
      }
    });
  });
  for (const phase of PHASES) {
    if (!seenPhases.has(phase)) {
      fail("phaseAdmission.phases", `is missing phase ${phase}`);
    }
  }
  return map;
}

export function assertPhaseAdmissionMap(value) {
  return validatePhaseAdmissionMap(value);
}
