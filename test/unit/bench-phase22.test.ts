import { strict as assert } from "node:assert";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { isRuntimeString } from "../../src/domain/runtime-type.js";

interface Phase22Probe {
  id: string;
  family: string;
  workload: {
    crossover: {
      relationship: string;
      threshold: number;
    };
  };
}

interface Phase22Catalog {
  mode: string;
  promotion: {
    requiredCi: boolean;
  };
  probes: Phase22Probe[];
}

type Phase22IdentityValue =
  | string
  | number
  | boolean
  | null
  | readonly Phase22IdentityValue[]
  | { readonly [key: string]: Phase22IdentityValue };

interface Phase22ChildMetrics {
  maxRSS: number;
  memoryUsage: Record<string, number>;
}

interface Phase22RawObservationInput {
  observationId: string;
  metrics: Record<string, number>;
  result: string;
}

interface Phase22RawObservation {
  observationId: string;
  capturedAt: string;
  metrics: Record<string, number | string>;
  result: string;
}

interface Phase22ParameterMap {
  cacheMode?: string;
  files?: number;
  pathCount?: number;
}

interface Phase22Artifact {
  artifactId: string;
  identity: string;
}

interface Phase22EvidenceAssemblyInput {
  probe: Phase22Probe | undefined;
  parameters: Phase22ParameterMap;
  environment: Phase22EnvironmentMetadata;
  rawObservation: Phase22RawObservation;
  artifact: Phase22Artifact;
}

interface Phase22EvidenceRecord {
  enforcementLane: string;
  limit: {
    provenance: string;
  };
}

interface Phase22DirectCommand {
  executable: string;
  args: string[];
}

interface Phase22EnvironmentMetadata {
  commit: string;
  platform: string;
  arch: string;
  cpu: string;
  node: string;
  rustToolchain: string;
  cacheMode: string;
}

interface Phase22Module {
  catalog: Phase22Catalog;
  REQUIRED_PROBE_IDS: readonly string[];
  validateCatalog(value: Phase22Catalog): Phase22Catalog;
  parseChildMetricsMarker(stderr: string): Phase22ChildMetrics | null;
  fixtureHash(identityInputs: Phase22IdentityValue): string;
  rawObservation(input: Phase22RawObservationInput): Phase22RawObservation;
  assembleEvidenceRecord(input: Phase22EvidenceAssemblyInput): Phase22EvidenceRecord;
  validateEvidenceRecord(value: Phase22EvidenceRecord): Phase22EvidenceRecord;
  buildDirectArgv(probeOrId: string, params?: Phase22ParameterMap): Phase22DirectCommand;
  environmentMetadata(input: Phase22EnvironmentOptions): Phase22EnvironmentMetadata;
}

interface Phase22EnvironmentOptions {
  cacheMode: string;
  cwd: string;
}

const catalogPath = new URL("../../bench/phase22-probes.json", import.meta.url);
const childMetricsPath = new URL("../../scripts/bench-child-metrics.mjs", import.meta.url);
// SAFETY: the URL resolves to the repository-owned Phase 22 module with the contract declared above.
const phase22 = (await import(
  new URL("../../scripts/bench-phase22.mjs", import.meta.url).href
)) as Phase22Module;
const repositoryRoot = fileURLToPath(new URL("../../", import.meta.url));

test("catalog contains every Phase 22 scheduled probe family", () => {
  const catalog: Phase22Catalog = JSON.parse(readFileSync(catalogPath, "utf8"));
  assert.equal(phase22.validateCatalog(catalog), catalog);
  assert.deepEqual(
    new Set(catalog.probes.map((probe: { id: string }) => probe.id)),
    new Set(phase22.REQUIRED_PROBE_IDS),
  );
  assert.equal(catalog.mode, "scheduled-characterization");
  assert.equal(catalog.promotion.requiredCi, false);
});

test("catalog entries carry linkage, fixture, oracle, artifact, ownership, and unknown limits", () => {
  const catalog = JSON.parse(readFileSync(catalogPath, "utf8"));
  for (const probe of catalog.probes) {
    assert.ok(
      probe.linkage.decisionIds.length + probe.linkage.invariantIds.length > 0,
      probe.id,
    );
    assert.ok(probe.workload.fixtureIdentityInputs.length > 0, probe.id);
    assert.ok(probe.oracle.correctness);
    assert.ok(probe.oracle.recovery);
    assert.ok(probe.metrics.length > 0);
    assert.ok(probe.expectedArtifact.identity);
    assert.ok(probe.ownership.owner);
    assert.ok(probe.ownership.exceptionAuthority);
    assert.equal(probe.limit.provenance, "unknown");
    assert.equal(probe.enforcementLane, "scheduled-characterization");
    assert.equal(probe.promotion.requiredCi, false);
  }
});

test("auto-discovery catalog has exact below, at, and above 10,000 relationships", () => {
  const probes = phase22.catalog.probes.filter(
    (probe: { family: string }) => probe.family === "auto-discovery-crossover",
  );
  assert.deepEqual(
    probes.map(
      (probe: { workload: { crossover: { relationship: string; threshold: number } } }) =>
        [probe.workload.crossover.relationship, probe.workload.crossover.threshold],
    ).sort(),
    [["above", 10000], ["at", 10000], ["below", 10000]],
  );
});

test("child marker parsing accepts one marker and rejects ambiguity", () => {
  const marker = "PHASE22_CHILD_METRICS_JSON=" + JSON.stringify({
    maxRSS: 42,
    memoryUsage: { rss: 100, heapTotal: 50, heapUsed: 25, external: 2, arrayBuffers: 1 },
  });
  const parsed = phase22.parseChildMetricsMarker(`product stderr\n${marker}\n`);
  assert.ok(parsed);
  assert.equal(parsed.maxRSS, 42);
  assert.equal(phase22.parseChildMetricsMarker("product stderr\n"), null);
  assert.throws(
    () => phase22.parseChildMetricsMarker(`${marker}\n${marker}\n`),
    /more than one marker/,
  );
  assert.match(readFileSync(childMetricsPath, "utf8"), /process\.resourceUsage\(\)/);
  assert.match(readFileSync(childMetricsPath, "utf8"), /process\.memoryUsage\(\)/);
});

test("fixture hashing is deterministic and order independent for identity objects", () => {
  const first = phase22.fixtureHash({ b: 2, a: ["fixture", 7] });
  const second = phase22.fixtureHash({ a: ["fixture", 7], b: 2 });
  assert.equal(first, second);
  assert.notEqual(first, phase22.fixtureHash({ a: ["fixture", 8], b: 2 }));
  assert.match(first, /^sha256:[0-9a-f]{64}$/);
});

test("evidence assembly validates through the shared evidence contract", () => {
  const probe = phase22.catalog.probes.find(
    (candidate: { id: string }) => candidate.id === "cold-version-startup",
  );
  const record = phase22.assembleEvidenceRecord({
    probe,
    parameters: { cacheMode: "cold" },
    environment: {
      commit: "test-commit",
      platform: "test-platform",
      arch: "test-arch",
      cpu: "test-cpu",
      node: "v-test",
      rustToolchain: "rustc test",
      cacheMode: "cold",
    },
    rawObservation: phase22.rawObservation({
      observationId: "test-observation",
      metrics: { wallTimeMs: 1, childMaxRSS: 2 },
      result: "passed",
    }),
    artifact: {
      artifactId: "test-artifact",
      identity: "raw-output:sha256:test",
    },
  });
  assert.equal(phase22.validateEvidenceRecord(record), record);
  assert.equal(record.enforcementLane, "scheduled-characterization");
  assert.equal(record.limit.provenance, "unknown");
});

test("direct argv adapters use executable and argv without shell wrappers", () => {
  const command = phase22.buildDirectArgv("large-worktree-status", { files: 123 });
  assert.equal(command.executable, process.execPath);
  assert.deepEqual(command.args.slice(1), [
    "--command",
    "status-summary",
    "--json",
    "--files",
    "123",
  ]);
  assert.equal(Object.prototype.hasOwnProperty.call(command, "shell"), false);
  assert.equal(command.args.includes("&&"), false);
});

test("field-scale probes reject missing parameters and do not invent caps", () => {
  assert.throws(
    () => phase22.buildDirectArgv("large-worktree-status", {}),
    /missing required workload parameter: files/,
  );
  assert.throws(
    () => phase22.buildDirectArgv("auto-discovery-crossover-below-10000", { pathCount: 10000 }),
    /pathCount must be below 10000/,
  );
  assert.deepEqual(
    phase22.buildDirectArgv("auto-discovery-crossover-at-10000", { pathCount: 10000 }).args.slice(-2),
    ["--path-count", "10000"],
  );
});

test("environment metadata includes commit, host, toolchain, and cache mode fields", () => {
  const metadata = phase22.environmentMetadata({ cacheMode: "warm", cwd: repositoryRoot });
  const keys: Array<keyof Phase22EnvironmentMetadata> = [
    "commit",
    "platform",
    "arch",
    "cpu",
    "node",
    "rustToolchain",
    "cacheMode",
  ];
  for (const key of keys) {
    assert.ok(isRuntimeString(metadata[key]));
  }
  assert.equal(metadata.cacheMode, "warm");
});
