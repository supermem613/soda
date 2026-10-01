import { strict as assert } from "node:assert";
import { existsSync, readFileSync } from "node:fs";
import { test } from "node:test";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { isRuntimeString } from "../../src/domain/runtime-type.js";

function findRepoRoot(start: string): string {
  let dir = start;
  for (;;) {
    const inCompiledMirror = dir.split(path.sep).includes("test-results");
    if (!inCompiledMirror && existsSync(path.join(dir, "package.json"))) {
      return dir;
    }
    const parent = path.dirname(dir);
    if (parent === dir) {
      throw new Error(`could not locate the repo root above ${start}`);
    }
    dir = parent;
  }
}

interface BudgetRule {
  file: string;
  nameIncludes: string;
  maxMs: number;
}

interface BudgetMetadata {
  provenance: string;
  source: string;
  owner: string;
  enforcementMeaning: string;
  recalibrationTrigger: string;
}

interface Budgets {
  defaultTestMs: number;
  slowThresholdMs: number;
  tests: BudgetRule[];
  metadata: {
    defaultTestMs: BudgetMetadata;
    slowThresholdMs: BudgetMetadata;
    tests: Array<BudgetMetadata & Pick<BudgetRule, "file" | "nameIncludes">>;
  };
}

const repoRoot = findRepoRoot(fileURLToPath(new URL(".", import.meta.url)));
const workflow = readFileSync(path.join(repoRoot, ".github", "workflows", "ci.yml"), "utf8");
// SAFETY: The checked perf-budgets fixture is consumed below through its declared owner contract.
const budgets = JSON.parse(
  readFileSync(path.join(repoRoot, "test", "perf-budgets.json"), "utf8"),
) as Budgets;

test("CI keeps npm run ci as the blocking TypeScript gate and removes PR perf-gate", () => {
  const ciStart = workflow.indexOf("  windows-node22-ci:");
  const characterizationStart = workflow.indexOf("\n  phase22-characterization:", ciStart);
  assert.notEqual(ciStart, -1);
  assert.notEqual(characterizationStart, -1);
  const ciJob = workflow.slice(ciStart, characterizationStart);

  assert.match(ciJob, /^\s+- run: npm run ci\s*$/m);
  assert.doesNotMatch(ciJob, /continue-on-error/);
  assert.doesNotMatch(workflow, /perf-gate/);
});

test("scheduled Phase 22 characterization is Windows-only, nonblocking, and retained as an artifact", () => {
  assert.match(workflow, /^\s+workflow_dispatch:\s*$/m);
  assert.match(workflow, /^\s+schedule:\s*[\r\n]+\s+- cron:/m);

  const characterizationStart = workflow.indexOf("  phase22-characterization:");
  const rustStart = workflow.indexOf("\n  windows-rust-lint:", characterizationStart);
  assert.notEqual(characterizationStart, -1);
  assert.notEqual(rustStart, -1);
  const characterizationJob = workflow.slice(characterizationStart, rustStart);

  assert.match(characterizationJob, /name: Phase 22 characterization \(non-release, nonblocking\)/);
  assert.match(
    characterizationJob,
    /if: \$\{\{\s*github\.event_name == 'schedule'\s*\|\|\s*github\.event_name == 'workflow_dispatch'\s*\}\}/,
  );
  assert.match(characterizationJob, /continue-on-error: true/);
  assert.match(characterizationJob, /runs-on: windows-latest/);
  assert.doesNotMatch(characterizationJob, /event_name == '(?:push|pull_request)'/);

  assert.equal((characterizationJob.match(/npm ci/g) ?? []).length, 1);
  assert.equal((characterizationJob.match(/npm run build:bundle/g) ?? []).length, 1);

  const probeCommands = [
    ...(characterizationJob.match(/^\s*node scripts\/bench-phase22\.mjs[^\r\n]*/gm) ?? []),
  ];
  assert.equal(probeCommands.length, 9);
  for (const probe of [
    "cold-version-startup",
    "cold-schema-startup",
    "cold-repository-status-startup",
  ]) {
    assert.ok(probeCommands.some((command) => command.includes(`--probe ${probe}`)), probe);
  }
  for (const probe of ["large-worktree-status", "large-worktree-opened"]) {
    for (const size of [2000, 10000, 40000]) {
      assert.ok(
        probeCommands.some(
          (command) => command.includes(`--probe ${probe}`) && command.includes(`--param files=${size}`),
        ),
        `${probe} files=${size}`,
      );
    }
  }
  assert.ok(probeCommands.every((command) => command.includes("--cache-mode")));
  assert.ok(characterizationJob.includes(".json"));
  assert.match(characterizationJob, /Out-File/);
  assert.doesNotMatch(
    probeCommands.join("\n"),
    /--(?:threshold|tolerance)(?:[=\s])/i,
  );

  const artifactStart = characterizationJob.indexOf("- name: Upload Phase 22 characterization evidence");
  assert.notEqual(artifactStart, -1);
  const artifact = characterizationJob.slice(artifactStart);
  assert.match(artifact, /if: always\(\)/);
  assert.match(artifact, /continue-on-error: true/);
  assert.match(artifact, /name: phase22-characterization-nonblocking/);
  assert.match(artifact, /path: test-results\/phase22-characterization\//);
  assert.match(artifact, /if-no-files-found: warn/);
});

test("active test budgets retain numeric compatibility values with honest provenance", () => {
  assert.equal(budgets.defaultTestMs, 180000);
  assert.equal(budgets.slowThresholdMs, 10000);
  assert.deepEqual(budgets.tests, [
    {
      file: "test/contracts/smoke/production.test.ts",
      nameIncludes: "contract+smoke",
      maxMs: 60000,
    },
  ]);
  assert.equal(
    budgets.tests.some((rule) => rule.file === "test/interop/sd-git-sync-contention.test.ts"),
    false,
  );

  const activeMetadata = [
    budgets.metadata.defaultTestMs,
    budgets.metadata.slowThresholdMs,
    ...budgets.metadata.tests,
  ];
  assert.equal(budgets.metadata.tests.length, budgets.tests.length);
  for (const metadata of activeMetadata) {
    assert.ok(["inherited", "unknown"].includes(metadata.provenance));
    for (const field of ["source", "owner", "enforcementMeaning", "recalibrationTrigger"] as const) {
      assert.ok(isRuntimeString(metadata[field]));
      assert.notEqual(metadata[field].trim(), "");
    }
    assert.doesNotMatch(JSON.stringify(metadata), /measured|ratified/i);
  }
  for (const rule of budgets.tests) {
    assert.ok(
      budgets.metadata.tests.some(
        (metadata) =>
          metadata.file === rule.file && metadata.nameIncludes === rule.nameIncludes,
      ),
      `${rule.file} ${rule.nameIncludes}`,
    );
  }
});
