import { existsSync, readFileSync } from "node:fs";
import { spawnSync } from "node:child_process";
import { isAbsolute, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { CONSTRUCTIVE_VERBS, verbOf } from "./contractVerbs.mjs";
import { isObjectOrNull } from "./runtime-type.mjs";

const repoRoot = resolve(fileURLToPath(new URL("..", import.meta.url)));

function normalizeFilePath(filePath) {
  return String(filePath ?? "").replace(/\\/g, "/");
}

function isContractFile(filePath) {
  const normalized = normalizeFilePath(filePath);
  return normalized.includes("test/contracts/");
}

function normalizeTestStatus(status) {
  const value = String(status ?? "").toLowerCase();
  return value === "fail" || value === "failed" || value === "failing" ? "fail" : "pass";
}

function normalizeGateReport(report, options = {}) {
  if (!report || !isObjectOrNull(report)) {
    return {
      summary: { totalCalls: 0, unrecordedSpawns: 0 },
      tests: [],
      groups: [],
    };
  }

  if (Array.isArray(report.tests) && report.summary && (Array.isArray(report.groups) || report.groups === undefined)) {
    return {
      summary: {
        totalCalls: Number(report.summary?.totalCalls ?? 0),
        unrecordedSpawns: Number(report.summary?.unrecordedSpawns ?? 0),
      },
      tests: report.tests.map((entry) => ({
        name: String(entry?.name ?? ""),
        status: normalizeTestStatus(entry?.status),
      })),
      groups: Array.isArray(report.groups) ? report.groups.map((group) => ({
        name: String(group?.name ?? ""),
        declaredFiles: Array.isArray(group?.declaredFiles) ? group.declaredFiles.map((file) => normalizeFilePath(file)) : [],
        setupCalls: Array.isArray(group?.setupCalls) ? group.setupCalls.map((setupCall) => ({
          file: normalizeFilePath(setupCall?.file),
          count: Number(setupCall?.count ?? 0),
        })) : [],
        unattributedSetupCalls: Array.isArray(group?.unattributedSetupCalls) ? group.unattributedSetupCalls.map((setupCall) => ({
          file: normalizeFilePath(setupCall?.file),
          count: Number(setupCall?.count ?? 0),
        })) : [],
        spawnCount: Number(group?.spawnCount ?? 0),
      })) : [],
    };
  }

  const files = Array.isArray(report.files) ? report.files : [];
  const summary = {
    totalCalls: 0,
    unrecordedSpawns: 0,
  };
  const tests = [];
  const groups = [];

  for (const file of files) {
    const filePath = normalizeFilePath(file?.file ?? file?.path ?? "");
    if (!filePath) {
      continue;
    }

    const calls = Array.isArray(file?.gitCalls) ? file.gitCalls : [];
    if (isContractFile(filePath)) {
      summary.totalCalls += calls.length;
      summary.unrecordedSpawns += Number(file?.gitSpawns ?? 0);
    }

    const status = Number(file?.fail ?? 0) > 0 || Number(file?.code ?? 0) !== 0 ? "fail" : "pass";
    tests.push({ name: filePath, status });

    if (options.group) {
      const setupCounts = new Map();
      const unattributedSetupCounts = new Map();
      for (const call of calls) {
        if (!CONSTRUCTIVE_VERBS.has(verbOf(call?.argv ?? []))) {
          continue;
        }
        const attributedFile = normalizeFilePath(call?.file ?? filePath);
        const count = Number(call?.count ?? 1);
        if (call?.builder == null) {
          if (options.group.builderScope?.map((file) => normalizeFilePath(file)).includes(attributedFile)) {
            unattributedSetupCounts.set(attributedFile, (unattributedSetupCounts.get(attributedFile) ?? 0) + count);
          }
        } else {
          setupCounts.set(attributedFile, (setupCounts.get(attributedFile) ?? 0) + count);
        }
      }
      const declaredFiles = options.group.builderScope
        ?.map((file) => normalizeFilePath(file))
        .filter((file) => filePath === file) ?? [];
      if (declaredFiles.length > 0) {
        groups.push({
          name: filePath,
          declaredFiles,
          setupCalls: [...setupCounts.entries()].map(([entryFile, count]) => ({ file: entryFile, count })),
          unattributedSetupCalls: [...unattributedSetupCounts.entries()]
            .map(([entryFile, count]) => ({ file: entryFile, count })),
          spawnCount: Number(file?.gitSpawns ?? 0),
        });
      }
    }
  }

  summary.unrecordedSpawns = Math.max(0, summary.unrecordedSpawns - summary.totalCalls);

  return { summary, tests, groups };
}

function parseCliArgs(argv) {
  const args = { max: null, group: null, report: null };
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index];
    if (arg === "--max") {
      const value = argv[index + 1];
      if (!value) {
        throw new Error("expected a value after --max");
      }
      args.max = Number(value);
      index += 1;
      continue;
    }
    if (arg === "--group") {
      const value = argv[index + 1];
      if (!value) {
        throw new Error("expected a value after --group");
      }
      args.group = value;
      index += 1;
      continue;
    }
    if (arg === "--report") {
      const value = argv[index + 1];
      if (!value) {
        throw new Error("expected a value after --report");
      }
      args.report = value;
      index += 1;
      continue;
    }
    throw new Error(`unexpected argument: ${arg}`);
  }
  return args;
}

function readBuilderGroupOptions(groupName, builderGroupsPath) {
  if (!groupName || !existsSync(builderGroupsPath)) {
    return null;
  }

  let parsed;
  try {
    parsed = JSON.parse(readFileSync(builderGroupsPath, "utf8"));
  } catch {
    return null;
  }

  if (!parsed || !isObjectOrNull(parsed)) {
    return null;
  }

  const entry = parsed[groupName] ?? parsed.groups?.[groupName];
  if (!entry) {
    return null;
  }

  const builderScope = Array.isArray(entry)
    ? entry
    : Array.isArray(entry.builderScope)
      ? entry.builderScope
      : Array.isArray(entry.files)
        ? entry.files
        : Array.isArray(entry.declaredFiles)
          ? entry.declaredFiles
          : [];

  if (!builderScope.length) {
    return null;
  }

  const result = {
    builderScope: builderScope.map((file) => normalizeFilePath(file)),
    requireAttribution: !Array.isArray(entry) && entry.requireAttribution === true,
  };
  if (!Array.isArray(entry) && entry.spawnCap !== undefined) {
    result.spawnCap = Number(entry.spawnCap);
  }
  if (!Array.isArray(entry) && entry.unattributedCap !== undefined) {
    result.unattributedCap = Number(entry.unattributedCap);
  }
  return result;
}

export function evaluateLaneGate(report, options = {}) {
  const normalizedReport = normalizeGateReport(report, options);
  const failures = [];
  const max = Number(options?.max ?? Number.POSITIVE_INFINITY);

  const totalCalls = Number(normalizedReport.summary?.totalCalls ?? 0);
  if (totalCalls > max) {
    failures.push(`totalCalls ${totalCalls} exceeds max ${max}`);
  }

  const unrecordedSpawns = Number(normalizedReport.summary?.unrecordedSpawns ?? 0);
  if (unrecordedSpawns > 0) {
    failures.push(`unrecordedSpawns ${unrecordedSpawns} exceeds max 0`);
  }

  if (options?.group) {
    const builderScope = Array.isArray(options.group?.builderScope)
      ? options.group.builderScope.map((file) => normalizeFilePath(file))
      : [];
    const unattributedSetupCalls = new Map();
    let groupSpawnCount = 0;
    for (const group of normalizedReport.groups ?? []) {
      const groupFiles = Array.isArray(group?.declaredFiles)
        ? group.declaredFiles.map((file) => normalizeFilePath(file))
        : [];
      if (groupFiles.some((file) => builderScope.includes(file))) {
        groupSpawnCount += Number(group?.spawnCount ?? 0);
        for (const setupCall of group.unattributedSetupCalls ?? []) {
          const attributedFile = normalizeFilePath(setupCall?.file);
          if (builderScope.includes(attributedFile)) {
            const count = Number(setupCall?.count ?? 0);
            unattributedSetupCalls.set(
              attributedFile,
              (unattributedSetupCalls.get(attributedFile) ?? 0) + count,
            );
          }
        }
      }
    }
    const configuredUnattributedCap = Number(options.group.unattributedCap);
    const unattributedCap = Number.isFinite(configuredUnattributedCap)
      ? configuredUnattributedCap
      : options.group.requireAttribution === true
        ? 0
        : null;
    const totalUnattributedSetupCalls = [...unattributedSetupCalls.values()]
      .reduce((total, count) => total + count, 0);
    if (unattributedCap !== null && totalUnattributedSetupCalls > unattributedCap) {
      for (const [file, count] of unattributedSetupCalls) {
        failures.push(`group unattributed setup calls ${count} for ${file} exceeds max ${unattributedCap}`);
      }
    }
    const spawnCap = Number(options.group.spawnCap);
    if (Number.isFinite(spawnCap) && groupSpawnCount > spawnCap) {
      failures.push(`group spawn count ${groupSpawnCount} exceeds spawnCap ${spawnCap}`);
    }
  }

  const failingTests = (normalizedReport.tests ?? []).filter((entry) => String(entry?.status ?? "").toLowerCase() === "fail");
  if (failingTests.length > 0) {
    failures.push(`failingTests ${failingTests.length} exceeds max 0`);
  }

  if (failures.length > 0) {
    return { kind: "reject", diagnostic: failures.join(" | ") };
  }

  return {
    kind: "accept",
    diagnostic: `accept: totalCalls ${totalCalls}, unrecordedSpawns ${unrecordedSpawns}, groups clear, tests passed`,
  };
}

function runCli() {
  const args = parseCliArgs(process.argv.slice(2));
  if (args.max === null || Number.isNaN(args.max)) {
    throw new Error("--max is required");
  }

  const reportPath = args.report ? (isAbsolute(args.report) ? args.report : resolve(repoRoot, args.report)) : resolve(repoRoot, "test-results/lane-gate.json");
  const builderGroupsPath = resolve(repoRoot, "test/contracts/builder-groups.json");
  const groupOptions = args.group ? readBuilderGroupOptions(args.group, builderGroupsPath) : null;
  const options = {
    max: args.max,
  };
  if (groupOptions) {
    options.group = groupOptions;
  }

  const child = spawnSync("node", ["test/run.mjs", "test/contracts/**/*.test.ts", "--report", reportPath], {
    cwd: repoRoot,
    stdio: "inherit",
  });

  if (!existsSync(reportPath)) {
    throw new Error(`lane report not found at ${reportPath}`);
  }

  const report = JSON.parse(readFileSync(reportPath, "utf8"));
  const verdict = evaluateLaneGate(report, options);
  process.stdout.write(`${verdict.diagnostic}\n`);
  if (child.status !== 0) {
    // A non-zero runner status can carry a budget rejection that the per-file results do not express, so runner status is checked independently of the verdict.
    const runnerStatus = child.status === null ? "null" : String(child.status);
    process.stdout.write(`runner status ${runnerStatus} (expected 0)\n`);
    process.exitCode = 1;
  } else {
    process.exitCode = verdict.kind === "accept" ? 0 : 1;
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    runCli();
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    process.stderr.write(`${message}\n`);
    process.exitCode = 1;
  }
}
