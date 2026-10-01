import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

interface AdmissionDecision {
  decisionId: string;
  summary: string;
  status: "blocked";
  unknownEvidence: true;
  evidenceIds: string[];
  policyArtifacts: string[];
}

interface AdmissionPhase {
  phase: number;
  decisions: AdmissionDecision[];
}

interface PhaseAdmissionMap {
  schemaVersion: number;
  phases: AdmissionPhase[];
}

interface MutableEvidenceFixture {
  schemaVersion: number;
  evidenceId: string;
  linkage: {
    decisionIds: string[];
    invariantIds: string[];
  };
  workload: {
    id: string;
    description: string;
    fixtureId: string;
    fixtureHash: string;
  };
  oracle: {
    correctness?: string;
    recovery?: string;
  };
  metrics: Array<{
    name: string;
    definition: string;
    unit: string;
    aggregation: string;
  }>;
  environment: {
    platform: string;
    arch: string;
    runtime: string;
  };
  rawObservations: Array<{
    observationId: string;
    capturedAt: string;
    metrics: Record<string, number>;
    result: string;
  }>;
  distribution?: {
    method: string;
    summary: string;
    sampleCount: number;
    confidence: string;
  };
  limit: {
    provenance: string;
    source: string;
    ratified?: boolean;
    reason?: string;
  };
  enforcementLane: string;
  instrumentation: {
    overhead: {
      status: string;
      method: string;
      result: string;
    };
    knownRegressionSensitivity: {
      controlled: boolean;
      detection: string;
      workload: string;
    };
  };
  artifact: {
    artifactId: string;
    identity: string;
  };
  ownership: {
    owner?: string;
    exceptionAuthority?: string;
  };
  promotionRules: {
    promoteToRequiredCi: string;
    dePromote: string;
  };
  recalibrationOrRollbackTrigger: {
    recalibrate: string;
    rollback: string;
  };
}

interface PerformanceEvidenceModule {
  EVIDENCE_SCHEMA_VERSION: number;
  PHASE_ADMISSION_SCHEMA_VERSION: number;
  assertRequiredCiPromotion(value: MutableEvidenceFixture): MutableEvidenceFixture;
  canPromoteToRequiredCi(value: MutableEvidenceFixture): boolean;
  validateEvidenceRecord(value: MutableEvidenceFixture): MutableEvidenceFixture;
  validatePhaseAdmissionMap(value: PhaseAdmissionMap): PhaseAdmissionMap;
}

// SAFETY: the URL resolves to the repository-owned performance evidence module with the contract declared above.
const performanceEvidence = (await import(
  new URL("../../scripts/performance-evidence.mjs", import.meta.url).href,
)) as PerformanceEvidenceModule;

const {
  EVIDENCE_SCHEMA_VERSION,
  PHASE_ADMISSION_SCHEMA_VERSION,
  assertRequiredCiPromotion,
  canPromoteToRequiredCi,
  validateEvidenceRecord,
  validatePhaseAdmissionMap,
} = performanceEvidence;

const here = path.dirname(fileURLToPath(import.meta.url));
const admissionPath = path.resolve(here, "../fixtures/performance/phase-admission.json");

function loadAdmissionMap(): PhaseAdmissionMap {
  const parsed: PhaseAdmissionMap = JSON.parse(readFileSync(admissionPath, "utf8"));
  return validatePhaseAdmissionMap(parsed);
}

interface ExpectedPhaseBlockers {
  readonly [phase: number]: Array<[string, string]>;
}

const expectedPhaseBlockers: ExpectedPhaseBlockers = {
  23: [
    ["por-23-process-execution-policy", "process-execution"],
    ["por-23-sbom", "sbom"],
    ["por-23-vulnerability-exception", "vulnerability"],
    ["por-23-fuzz", "fuzz"],
    ["por-23-provenance", "provenance"],
    ["por-23-incident-ownership", "incident ownership"],
  ],
  24: [
    ["por-24-platform-topology", "windows-only versus multi-platform"],
    ["por-24-msi-identity-scope", "msi identity and installation scope"],
    ["por-24-path-npm-install-ownership", "path and npm-install ownership"],
    ["por-24-signing-custody", "signing custody"],
    ["por-24-channels-artifact-host", "release channels and artifact host"],
    ["por-24-authoritative-version", "authoritative version"],
    ["por-24-updater", "updater"],
    ["por-24-reproducibility", "reproducibility"],
  ],
  25: [
    ["por-25-persisted-schema-inventory", "persisted schema"],
    ["por-25-supported-legacy-versions", "supported legacy versions"],
    ["por-25-migration-timing-mode", "migration timing and mode"],
    ["por-25-backup-rollback", "backup and rollback"],
    ["por-25-mixed-version-detection", "mixed-version"],
    ["por-25-interruption-transaction-semantics", "interruption transaction semantics"],
    ["por-25-compatibility-matrix", "compatibility matrix"],
  ],
  26: [
    ["por-26-safe-mutation-shadowing", "safe mutation shadowing"],
    ["por-26-repository-cohort", "representative repository cohort"],
    ["por-26-telemetry-privacy", "telemetry and privacy"],
    ["por-26-mismatch-taxonomy", "mismatch taxonomy"],
    ["por-26-frozen-oracle", "frozen oracle"],
    ["por-26-stop-success-criteria", "stop and success criteria"],
    ["por-26-triage-ownership", "triage ownership"],
  ],
  27: [
    ["por-27-soak-duration-workloads", "soak duration and workloads"],
    ["por-27-concurrency-long-agent-duration", "concurrency and long-agent duration"],
    ["por-27-measured-budgets", "measured budgets"],
    ["por-27-failure-reset-rules", "failure and reset rules"],
    ["por-27-upgrade-interruption-injection", "upgrade and interruption injection"],
    ["por-27-signoff-owners", "signoff owners"],
    ["por-27-retained-evidence", "retained evidence"],
  ],
  28: [
    ["por-28-entry-point-cutover", "entry-point cutover"],
    ["por-28-npm-retirement-launcher-policy", "npm retirement and launcher policy"],
    ["por-28-version-updater-behavior", "version and updater behavior"],
    ["por-28-release-rollback-authority", "release rollback authority"],
    ["por-28-allowed-deprecations", "allowed deprecations"],
    ["por-28-typescript-oracle-retention", "typescript oracle"],
    ["por-28-zero-unresolved-mismatch-proof", "zero unresolved mismatches"],
  ],
  29: [
    ["por-29-released-artifact-verification", "released artifacts"],
    ["por-29-support-security-ownership", "support and security ownership"],
    ["por-29-normative-compatibility-docs", "normative compatibility documentation"],
    ["por-29-evidence-retention", "evidence retention"],
    ["por-29-release-bit-migration-rollback", "release-bit migration and rollback"],
    ["por-29-sidequest-commit-proof", "sidequest and commit"],
    ["por-29-abandoned-cpp-final-status", "abandoned-c++"],
    ["por-29-por-completion-conditions", "por completion conditions"],
  ],
};

const completeEvidence: MutableEvidenceFixture = {
  schemaVersion: EVIDENCE_SCHEMA_VERSION,
  evidenceId: "evidence.phase22.complete-example",
  linkage: {
    decisionIds: ["por-23-workload-fixture-identity"],
    invariantIds: ["invariant.fixture-identity"],
  },
  workload: {
    id: "review-file-navigation",
    description: "A representative review navigation workload.",
    fixtureId: "fixture.review-file-navigation.v1",
    fixtureHash: "sha256:fixture-hash-for-example",
  },
  oracle: {
    correctness: "The committed fixture produces the expected review index.",
    recovery: "The recovery fixture restores the expected review state.",
  },
  metrics: [
    {
      name: "navigation-latency",
      definition: "Elapsed time for the bounded navigation operation.",
      unit: "milliseconds",
      aggregation: "median and distribution",
    },
  ],
  environment: {
    platform: "windows",
    arch: "x64",
    runtime: "node-22",
  },
  rawObservations: [
    {
      observationId: "observation-1",
      capturedAt: "2026-09-30T00:00:00Z",
      metrics: {
        navigationLatency: 12,
      },
      result: "oracle-pass",
    },
  ],
  distribution: {
    method: "ordered observations with median and tail summary",
    summary: "The recorded distribution is stable for this characterization run.",
    sampleCount: 1,
    confidence: "characterization",
  },
  limit: {
    provenance: "provisional",
    source: "phase-22-characterization",
    ratified: true,
  },
  enforcementLane: "required-ci",
  instrumentation: {
    overhead: {
      status: "measured",
      method: "paired instrumented and uninstrumented runs",
      result: "overhead is recorded with the observation set",
    },
    knownRegressionSensitivity: {
      controlled: true,
      detection: "controlled fixture detects the seeded known regression",
      workload: "review-file-navigation-regression-control",
    },
  },
  artifact: {
    artifactId: "artifact.phase22.complete-example",
    identity: "sha256:artifact-identity-for-example",
  },
  ownership: {
    owner: "performance-maintainers",
    exceptionAuthority: "repository-maintainers",
  },
  promotionRules: {
    promoteToRequiredCi: "Promote only after the oracle, provenance, overhead, and sensitivity checks pass.",
    dePromote: "De-promote when the oracle, evidence, or provenance becomes invalid.",
  },
  recalibrationOrRollbackTrigger: {
    recalibrate: "Recalibrate after a workload, fixture, environment, or distribution change.",
    rollback: "Rollback or de-promote after an unexplained oracle failure or known regression.",
  },
};

test("committed Phase 23-29 admission map is versioned and remains blocked on unknown evidence", () => {
  const admission = loadAdmissionMap();
  // SAFETY: validatePhaseAdmissionMap immediately proves the loaded JSON matches this owner contract.
  const validated = validatePhaseAdmissionMap(admission) as PhaseAdmissionMap;
  assert.equal(validated.schemaVersion, PHASE_ADMISSION_SCHEMA_VERSION);
  assert.equal(validated.phases.length, 7);
  assert.deepEqual(
    validated.phases.map((phase) => phase.phase),
    [23, 24, 25, 26, 27, 28, 29],
  );
  for (const phase of validated.phases) {
    assert.ok(phase.decisions.length > 0, `phase ${phase.phase} needs a blocking decision`);
    const expectedBlockers = expectedPhaseBlockers[phase.phase];
    assert.ok(expectedBlockers, `phase ${phase.phase} needs accepted blocker assertions`);
    assert.equal(
      phase.decisions.length,
      expectedBlockers.length,
      `phase ${phase.phase} must contain only accepted phase-specific blockers`,
    );
    const decisionsById = new Map(phase.decisions.map((decision) => [decision.decisionId, decision]));
    for (const [decisionId, summaryMarker] of expectedBlockers) {
      const decision = decisionsById.get(decisionId);
      assert.ok(decision, `${decisionId} must be an accepted blocker`);
      assert.match(
        decision.summary.toLowerCase(),
        new RegExp(summaryMarker.toLowerCase().replace(/[.*+?^${}()|[\]\\]/g, "\\$&")),
        `${decisionId} must name its accepted phase-specific blocker`,
      );
    }
    for (const decision of phase.decisions) {
      assert.equal(decision.status, "blocked");
      assert.equal(decision.unknownEvidence, true);
      assert.ok(
        decision.evidenceIds.length > 0 || decision.policyArtifacts.length > 0,
        `${decision.decisionId} needs evidence or policy linkage`,
      );
    }
  }
});

test("complete decision-linked evidence passes validation and required-CI admission", () => {
  const validated = validateEvidenceRecord(completeEvidence);
  assert.equal(validated.evidenceId, "evidence.phase22.complete-example");
  assert.equal(canPromoteToRequiredCi(validated), true);
  assert.doesNotThrow(() => assertRequiredCiPromotion(validated));
});

test("required-CI admission rejects evidence without a decision or invariant link", () => {
  const evidence = structuredClone(completeEvidence);
  evidence.linkage = { decisionIds: [], invariantIds: [] };
  assert.throws(
    () => assertRequiredCiPromotion(evidence),
    /linkage: must contain at least one decisionId or invariantId/,
  );
});

test("required-CI admission rejects unknown limits", () => {
  const evidence = structuredClone(completeEvidence);
  evidence.limit = {
    provenance: "unknown",
    source: "unresolved",
    reason: "No accepted limit yet.",
  };
  assert.throws(
    () => assertRequiredCiPromotion(evidence),
    /limit\.provenance: required-CI promotion cannot use unknown limits/,
  );
});

test("required-CI admission rejects a missing correctness or recovery oracle", () => {
  for (const field of ["correctness", "recovery"] as const) {
    const evidence = structuredClone(completeEvidence);
    delete evidence.oracle[field];
    assert.throws(
      () => assertRequiredCiPromotion(evidence),
      new RegExp(`oracle\\.${field}: must be a non-empty string`),
    );
  }
});

test("required-CI admission rejects missing owner or exception authority", () => {
  for (const field of ["owner", "exceptionAuthority"] as const) {
    const evidence = structuredClone(completeEvidence);
    delete evidence.ownership[field];
    assert.throws(
      () => assertRequiredCiPromotion(evidence),
      new RegExp(`ownership\\.${field}: must be a non-empty string`),
    );
  }
});

test("required-CI admission rejects absent raw observations or distribution", () => {
  const noRawObservations = structuredClone(completeEvidence);
  noRawObservations.rawObservations = [];
  assert.throws(
    () => assertRequiredCiPromotion(noRawObservations),
    /rawObservations: must be a non-empty array/,
  );

  const noDistribution = structuredClone(completeEvidence);
  noDistribution.distribution = undefined;
  assert.throws(
    () => assertRequiredCiPromotion(noDistribution),
    /distribution: must be an object/,
  );
});

test("required-CI admission rejects unmeasured instrumentation overhead", () => {
  const evidence = structuredClone(completeEvidence);
  evidence.instrumentation.overhead.status = "unmeasured";
  assert.throws(
    () => assertRequiredCiPromotion(evidence),
    /instrumentation\.overhead\.status: required-CI promotion needs measured instrumentation overhead/,
  );
});

test("required-CI admission rejects missing controlled known-regression detection", () => {
  const evidence = structuredClone(completeEvidence);
  evidence.instrumentation.knownRegressionSensitivity.controlled = false;
  assert.throws(
    () => assertRequiredCiPromotion(evidence),
    /instrumentation\.knownRegressionSensitivity\.controlled: required-CI promotion needs controlled known-regression detection/,
  );
});
