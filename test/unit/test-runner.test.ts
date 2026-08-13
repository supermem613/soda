import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { exclusiveFilePaths, filterRunnableFiles, resolveRouting, runRunnerInProcess as runRunnerEntry } from "../run.mjs";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(HERE, "..", "..");

function escapeRegex(value: string): string {
  return value.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

function createOutputCapture() {
  let stdout = "";
  let stderr = "";
  return {
    get stdout() {
      return stdout;
    },
    get stderr() {
      return stderr;
    },
    log(...args: readonly unknown[]) {
      stdout += `${args.map((arg) => String(arg)).join(" ")}\n`;
    },
    error(...args: readonly unknown[]) {
      stderr += `${args.map((arg) => String(arg)).join(" ")}\n`;
    },
    writeStdout(chunk: string | Uint8Array) {
      stdout += String(chunk);
      return true;
    },
    writeStderr(chunk: string | Uint8Array) {
      stderr += String(chunk);
      return true;
    },
  };
}

type SyntheticStatus = "pass" | "fail";

type SyntheticTestTiming = {
  file: string;
  name: string;
  durationMs: number;
  status: SyntheticStatus;
};

type SyntheticRunResult = {
  file: string;
  stdout: string;
  code: number;
  tests: number;
  pass: number;
  fail: number;
  testTimings: SyntheticTestTiming[];
  durationMs: number;
};

type RunnerOptions = {
  discoverFiles?: (patterns: readonly string[]) => readonly string[];
  runFileInProcess?: (file: string, opts?: unknown, env?: NodeJS.ProcessEnv) => Promise<SyntheticRunResult>;
};

async function runRunner(args: readonly string[], envOverrides: NodeJS.ProcessEnv = {}, runnerOptions: RunnerOptions = {}) {
  const output = createOutputCapture();
  const result = await runRunnerEntry(args, {
    envOverrides: { ...process.env, SODA_TEST_PAL: "production", ...envOverrides },
    ...output,
    ...runnerOptions,
  });
  return {
    status: result.status,
    stdout: output.stdout,
    stderr: output.stderr,
  };
}

function passResult(file: string, name: string, durationMs = 12): SyntheticRunResult {
  return {
    file,
    stdout: `TAP version 13\nok 1 - ${name}\n  ---\n  duration_ms: ${durationMs}\n  type: 'test'\n# tests 1\n# pass 1\n# fail 0`,
    code: 0,
    tests: 1,
    pass: 1,
    fail: 0,
    testTimings: [{ file, name, durationMs, status: "pass" }],
    durationMs,
  };
}

function timedPassResult(file: string): SyntheticRunResult {
  const timings = Array.from({ length: 12 }, (_, index): SyntheticTestTiming => ({
    file,
    name: `timed pass ${String(index + 1).padStart(2, "0")}`,
    durationMs: 120 - index,
    status: "pass",
  }));
  return {
    file,
    stdout: "TAP version 13\n# tests 12\n# pass 12\n# fail 0",
    code: 0,
    tests: 12,
    pass: 12,
    fail: 0,
    testTimings: timings,
    durationMs: 121,
  };
}

function failResult(file: string): SyntheticRunResult {
  return {
    file,
    stdout: `TAP version 13\nnot ok 1 - fails\n  ---\n  duration_ms: 15\n  location: '${file}:7:3'\n  message: 'boom'\n  type: 'test'\n# tests 1\n# pass 0\n# fail 1`,
    code: 1,
    tests: 1,
    pass: 0,
    fail: 1,
    testTimings: [{ file, name: "fails", durationMs: 15, status: "fail" }],
    durationMs: 16,
  };
}

function syntheticRunnerOptions(results: readonly SyntheticRunResult[]): RunnerOptions {
  const byFile = new Map(results.map((result) => [result.file, result]));
  return {
    discoverFiles: () => results.map((result) => result.file),
    runFileInProcess: async (file: string) => {
      const result = byFile.get(file);
      assert.ok(result, `missing synthetic result for ${file}`);
      return result;
    },
  };
}

const ansi = String.raw`\x1b\[[0-9;]*m`;
const ansiRegex = new RegExp(ansi, "g");
const coloredPassRegex = new RegExp(`${ansi}PASS${ansi}`);
const coloredFailRegex = new RegExp(`${ansi}FAIL${ansi}`);

function stripAnsi(value: string): string {
  return value.replace(ansiRegex, "");
}

function listTestSources(dir: string): string[] {
  const out: string[] = [];
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    if (entry.name === "node_modules" || entry.name === "test-results" || entry.name.startsWith(".runner-")) {
      continue;
    }
    const abs = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      out.push(...listTestSources(abs));
    } else if (entry.isFile() && abs.endsWith(".ts")) {
      out.push(abs);
    }
  }
  return out;
}

describe("test runner", () => {
  it("can exercise reporting without spawning worker fixtures", async () => {
    const syntheticFile = "test/unit/synthetic-runner.test.ts";
    const run = await runRunner([syntheticFile], {}, syntheticRunnerOptions([passResult(syntheticFile, "synthetic")]));

    assert.equal(run.status, 0, run.stderr || run.stdout);
    assert.match(stripAnsi(run.stdout), /^PASS tests=1 files=1 pass=1 fail=0 durationMs=\d+$/m);
  });

  it("does not route temporary runner fixtures through synthetic source discovery", () => {
    const testDir = path.join(REPO_ROOT, "test", "unit", `.runner-discovery-${process.pid}`);
    const testFile = path.join(testDir, "temporary.test.ts");
    fs.mkdirSync(testDir, { recursive: true });
    fs.writeFileSync(testFile, "");

    try {
      const sources = listTestSources(path.join(REPO_ROOT, "test"));

      assert.equal(sources.includes(testFile), false);
      assert.ok(sources.some((file) => file.endsWith(path.join("test", "unit", "test-runner.test.ts"))));
    } finally {
      fs.rmSync(testDir, { recursive: true, force: true });
    }
  });

  it("runs every file in a worker with in-file node:test concurrency disabled", () => {
    // The worker bootstrap is an eval string inside run.mjs. Spawning a real
    // worker only to assert two constants costs ~600ms; pin the source instead.
    const runnerSource = fs.readFileSync(path.join(REPO_ROOT, "test", "run.mjs"), "utf8");
    assert.match(runnerSource, /process\.execArgv\.includes\("--test-concurrency=false"\)/);
    assert.match(runnerSource, /process\.execArgv\.push\("--test-concurrency=false"\)/);
    assert.match(runnerSource, /globalThis\.__SODA_TEST_WORKER\s*=\s*true/);
  });

  it("replays worker stdout through runner failure output", async () => {
    // Real workers merge rawStdout into the failure payload. Synthetic results
    // already carry the final stdout the outer runner prints.
    const rel = "test/unit/synthetic-stdio-fail.test.ts";
    const result: SyntheticRunResult = {
      file: rel,
      stdout: [
        "TAP version 13",
        "not ok 1 - fails after logging",
        "  ---",
        "  duration_ms: 12",
        "  message: 'boom'",
        "  type: 'test'",
        "# tests 1",
        "# pass 0",
        "# fail 1",
        '{"ok":true,"leaked":"diagnostic"}',
      ].join("\n"),
      code: 1,
      tests: 1,
      pass: 0,
      fail: 1,
      testTimings: [{ file: rel, name: "fails after logging", durationMs: 12, status: "fail" }],
      durationMs: 13,
    };
    const run = await runRunner([rel], {}, syntheticRunnerOptions([result]));

    assert.equal(run.status, 1, run.stderr || run.stdout);
    assert.match(run.stdout, /"leaked":"diagnostic"/);
  });

  it("routes contracts to production and every other supported test layer to memory", () => {
    const routing = resolveRouting();

    assert.equal(routing.palFor("test/contracts/git/basic-contract.test.js"), "production");
    assert.equal(routing.palFor("test/component/status.test.js"), "memory");
    assert.equal(routing.palFor("test/unit/test-runner.test.js"), "memory");
    assert.equal(routing.palFor("test/golden/runner.test.js"), "memory");
  });

  it("reserves half of the global worker cap for production contracts until they drain", async () => {
    const memoryFiles = Array.from({ length: 6 }, (_, index) => `test/unit/memory-${index}.test.ts`);
    const productionFiles = Array.from({ length: 4 }, (_, index) => `test/contracts/git/production-${index}.test.ts`);
    const files = [...memoryFiles, ...productionFiles];
    const active = new Map<string, () => void>();
    const started: string[] = [];
    const waitUntil = async (predicate: () => boolean) => {
      for (let attempt = 0; attempt < 100; attempt += 1) {
        if (predicate()) {
          return;
        }
        await new Promise<void>((resolve) => setImmediate(resolve));
      }
      assert.fail("scheduler did not reach the expected state");
    };
    const runFileInProcess = (file: string) => new Promise<SyntheticRunResult>((resolve) => {
      started.push(file);
      active.set(file, () => {
        active.delete(file);
        resolve(passResult(file, file));
      });
    });
    const runPromise = runRunner(["--concurrency", "4", ...files], { SODA_TEST_PAL: "memory" }, {
      discoverFiles: () => files,
      runFileInProcess,
    });

    try {
      await waitUntil(() => active.size === 4);
      assert.equal([...active.keys()].filter((file) => file.startsWith("test/contracts/")).length, 2);
      assert.equal([...active.keys()].filter((file) => file.startsWith("test/unit/")).length, 2);

      for (const file of [...active.keys()].filter((candidate) => candidate.startsWith("test/contracts/"))) {
        active.get(file)?.();
      }
      await waitUntil(() => started.filter((file) => file.startsWith("test/contracts/")).length === 4);
      for (const file of [...active.keys()].filter((candidate) => candidate.startsWith("test/contracts/"))) {
        active.get(file)?.();
      }
      await waitUntil(() => active.size === 4 && [...active.keys()].every((file) => file.startsWith("test/unit/")));
    } finally {
      while (active.size > 0) {
        for (const resolve of [...active.values()]) {
          resolve();
        }
        await new Promise<void>((resolve) => setImmediate(resolve));
      }
    }

    const run = await runPromise;
    assert.equal(run.status, 0, run.stderr || run.stdout);
  });

  it("runs detached-worker contracts without concurrent test files", async () => {
    const [exclusive] = exclusiveFilePaths();
    assert.ok(exclusive, "the runner must declare its detached-worker contract");
    const files = [
      exclusive,
      "test/contracts/git/production.test.ts",
      "test/unit/memory-a.test.ts",
      "test/unit/memory-b.test.ts",
      "test/unit/memory-c.test.ts",
    ];
    const started: string[] = [];
    let exclusiveActive = false;
    let productionOverlap = false;
    const runFileInProcess = async (file: string): Promise<SyntheticRunResult> => {
      started.push(file);
      if (file === exclusive) {
        exclusiveActive = true;
      } else if (file.startsWith("test/contracts/") && exclusiveActive) {
        productionOverlap = true;
      }
      await new Promise<void>((resolve) => setImmediate(resolve));
      if (file === exclusive) {
        exclusiveActive = false;
      }
      return passResult(file, file);
    };
    const run = await runRunner(["--concurrency", "4", ...files], { SODA_TEST_PAL: "memory" }, {
      discoverFiles: () => files,
      runFileInProcess,
    });

    assert.equal(run.status, 0, run.stderr || run.stdout);
    assert.equal(started[0], exclusive, "the production-exclusive contract must start before ordinary production work");
    assert.equal(
      productionOverlap,
      false,
      `ordinary production work must not overlap the detached-worker contract: ${JSON.stringify(started)}`,
    );
    assert.ok(started.some((file) => file.startsWith("test/contracts/") && file !== exclusive));
  });

  it("keeps every exclusive test-runner path anchored to a real test file", () => {
    for (const file of exclusiveFilePaths()) {
      assert.equal(fs.existsSync(path.join(REPO_ROOT, file)), true, `exclusive test file must exist: ${file}`);
    }
  });

  it("preserves an explicit PAL override for exclusive files", async () => {
    const [exclusive] = exclusiveFilePaths();
    assert.ok(exclusive);
    let observedPal: string | undefined;

    const run = await runRunner(["--pal", "memory", exclusive], {}, {
      discoverFiles: () => [exclusive],
      runFileInProcess: async (file, _opts, env) => {
        observedPal = env?.SODA_TEST_PAL;
        return passResult(file, file);
      },
    });

    assert.equal(run.status, 0, run.stderr || run.stdout);
    assert.equal(observedPal, "memory");
  });

  it("routes direct no-mode unit slices to memory by default", () => {
    const routing = resolveRouting({ mode: null, precompiled: false }, {});

    assert.equal(routing.palFor("test/unit/sidequest-setup.test.ts"), "memory");
  });
 
  it("keeps candidates when platform excludes are empty", () => {
    // pal-manifest platformExcludes is empty while no interop lane remains on disk.
    const files = filterRunnableFiles(
      ["test/interop/posix-exec-bit.test.js", "test/interop/doctor-production.test.js", "test/unit/test-runner.test.js"],
      { mode: "ci", precompiled: true },
      "win32",
    );

    assert.deepEqual(files, [
      "test/interop/posix-exec-bit.test.js",
      "test/interop/doctor-production.test.js",
      "test/unit/test-runner.test.js",
    ]);
  });

  it("fails unknown options through the parser", async () => {
    const rel = "test/unit/synthetic-pass.test.ts";
    const run = await runRunner(["--bogus", rel], {}, syntheticRunnerOptions([passResult(rel, "passes")]));
    const output = `${run.stdout}\n${run.stderr}`;

    assert.equal(run.status, 2, run.stderr || run.stdout);
    assert.match(output, /Unknown option: --bogus/);
    assert.match(output, /Usage: node test\/run\.mjs/);
  });

  it("keeps scheduling requirements out of node:test skip options", () => {
    const offenders = listTestSources(path.join(REPO_ROOT, "test"))
      .map((abs) => path.relative(REPO_ROOT, abs).split(path.sep).join("/"))
      .filter((rel) => rel !== "test/unit/test-runner.test.ts")
      .filter((rel) => {
        const source = fs.readFileSync(path.join(REPO_ROOT, rel), "utf8");
        return source.includes("{ skip:");
      });

    assert.deepEqual(offenders, [], "move platform, PAL, dist, and fixture scheduling into runner metadata instead of node:test skip options");
  });

  it("fails a test file that emits a node:test skip event", async () => {
    // Worker converts skip events to not-ok TAP with skip id. Outer runner
    // presentation is what this case pins; worker conversion stays in run.mjs
    // source (see concurrency/bootstrap guard above and the cancelled formula).
    const rel = "test/unit/synthetic-skip-event.test.ts";
    const result: SyntheticRunResult = {
      file: rel,
      stdout: [
        "TAP version 13",
        "not ok 1 - temporary skip",
        "  ---",
        "  duration_ms: 1",
        "  message: 'skip id: not allowed'",
        "  type: 'test'",
        "# tests 1",
        "# pass 0",
        "# fail 1",
      ].join("\n"),
      code: 1,
      tests: 1,
      pass: 0,
      fail: 1,
      testTimings: [{ file: rel, name: "temporary skip", durationMs: 1, status: "fail" }],
      durationMs: 2,
    };
    const run = await runRunner([rel], {}, syntheticRunnerOptions([result]));
    const plain = stripAnsi(run.stdout);

    assert.equal(run.status, 1, run.stderr || run.stdout);
    assert.match(plain, new RegExp(`^FAIL ${escapeRegex(rel)}   failed=1   total=1   durationMs=\\d+$`, "m"));
    assert.match(plain, /not ok\s+\d+\s+-\s+temporary skip/m);
    assert.match(plain, /skip id: not allowed/);
  });

  it("fails a test file with node:test cancelled tests as failed tests", async () => {
    // Pin the worker fail-count formula in source; pin outer FAIL presentation
    // with synthetic TAP shaped like a cancelled child.
    const runnerSource = fs.readFileSync(path.join(REPO_ROOT, "test", "run.mjs"), "utf8");
    assert.match(
      runnerSource,
      /const failed = Number\(counts\.failed \?\? 0\) \+ cancelled \+ unsupportedSkips;/,
    );
    assert.match(runnerSource, /const cancelled = Number\(counts\.cancelled \?\? 0\);/);

    const rel = "test/unit/synthetic-cancelled-event.test.ts";
    const result: SyntheticRunResult = {
      file: rel,
      stdout: [
        "TAP version 13",
        "not ok 1 - cancelled child",
        "  ---",
        "  duration_ms: 1",
        "  message: 'test did not finish before its parent and was cancelled'",
        "  type: 'test'",
        "# tests 1",
        "# pass 0",
        "# fail 1",
      ].join("\n"),
      code: 1,
      tests: 1,
      pass: 0,
      fail: 1,
      testTimings: [{ file: rel, name: "cancelled child", durationMs: 1, status: "fail" }],
      durationMs: 2,
    };
    const run = await runRunner([rel], {}, syntheticRunnerOptions([result]));
    const plain = stripAnsi(run.stdout);

    assert.equal(run.status, 1, run.stderr || run.stdout);
    assert.match(plain, new RegExp(`^FAIL ${escapeRegex(rel)}   failed=1   total=1   durationMs=\\d+$`, "m"));
    assert.match(plain, /not ok\s+\d+\s+-\s+cancelled child/m);
    assert.match(plain, /test did not finish before its parent and was cancelled/);
    assert.match(plain, /^FAIL tests=1 files=1 pass=0 fail=1 durationMs=\d+$/m);
  });

  it("emits a quiet colored pass summary without raw TAP on success", async () => {
    const rel = "test/unit/synthetic-pass.test.ts";
    const run = await runRunner([rel], {}, syntheticRunnerOptions([passResult(rel, "passes")]));
    const plain = stripAnsi(run.stdout);

    assert.equal(run.status, 0, run.stderr || run.stdout);
    assert.match(run.stdout, coloredPassRegex);
    assert.match(plain, /^PASS tests=1 files=1 pass=1 fail=0 durationMs=\d+$/m);
    assert.doesNotMatch(plain, new RegExp(`^PASS ${escapeRegex(rel)}\\b`, "m"));
    assert.doesNotMatch(plain, /(^|\n)ok\s+\d+\s+-/m);
    assert.doesNotMatch(plain, /(^|\n)# tests\s+\d+/m);
  });

  it("writes report JSON with totals and per-file details for default runs", async () => {
    const tempDir = fs.mkdtempSync(path.join(REPO_ROOT, "test", "unit", ".runner-report-"));
    const reportFile = path.join(tempDir, "report.json");

    try {
      const rel = "test/unit/synthetic-report.test.ts";
      const run = await runRunner(
        ["--report", reportFile, rel],
        {},
        syntheticRunnerOptions([passResult(rel, "records report data")]),
      );
      const report = JSON.parse(fs.readFileSync(reportFile, "utf8"));

      assert.equal(run.status, 0, run.stderr || run.stdout);
      assert.equal(report.totals.tests, 1);
      assert.equal(report.totals.pass, 1);
      assert.equal(report.totals.fail, 0);
      assert.deepEqual(report.patterns, [rel]);
      assert.equal(report.files[0].file, rel);
      assert.equal(report.files[0].code, 0);
      assert.equal(report.files[0].tests, 1);
      assert.equal(report.files[0].pass, 1);
      assert.equal(report.files[0].fail, 0);
      assert.equal(report.files[0].testTimings[0].name, "records report data");
      assert.equal(report.files[0].testTimings[0].status, "pass");
      assert.equal(report.slowFiles[0].file, rel);
      assert.equal(report.slowTests[0].name, "records report data");
      assert.equal(report.slowTests[0].status, "pass");
    } finally {
      fs.rmSync(tempDir, { recursive: true, force: true });
    }
  });

  it("prints file progress for serial runs", async () => {
    const firstRel = "test/unit/synthetic-first.test.ts";
    const secondRel = "test/unit/synthetic-second.test.ts";
    const run = await runRunner(
      ["--concurrency", "1", firstRel, secondRel],
      {},
      syntheticRunnerOptions([passResult(firstRel, "first"), passResult(secondRel, "second")]),
    );
    const stderrPlain = stripAnsi(run.stderr);

    assert.equal(run.status, 0, run.stderr || run.stdout);
    assert.doesNotMatch(stripAnsi(run.stdout), /^# running /m);
    assert.match(stderrPlain, new RegExp(`# running 1/2 ${escapeRegex(firstRel)}`));
    assert.match(stderrPlain, new RegExp(`# running 2/2 ${escapeRegex(secondRel)}`));
  });

  it("colors slow verbose entries and replays failure detail with annotations", async () => {
    const passRel = "test/unit/synthetic-verbose-pass.test.ts";
    const timedRel = "test/unit/synthetic-timed-pass.test.ts";
    const failRel = "test/unit/synthetic-verbose-fail.test.ts";
    const quietRun = await runRunner([passRel], {}, syntheticRunnerOptions([passResult(passRel, "passes")]));
    const quietPlain = stripAnsi(quietRun.stdout);
    assert.equal(quietRun.status, 0, quietRun.stderr || quietRun.stdout);
    assert.doesNotMatch(quietPlain, /^# Slowest files$/m);

    const timedRun = await runRunner([timedRel], {}, syntheticRunnerOptions([timedPassResult(timedRel)]));
    const timedPlain = stripAnsi(timedRun.stdout);
    assert.equal(timedRun.status, 0, timedRun.stderr || timedRun.stdout);
    assert.match(timedPlain, /^# Slowest tests$/m);
    const slowRows = timedPlain
      .split(/\r?\n/)
      .slice(timedPlain.split(/\r?\n/).findIndex((line) => line === "# Slowest tests") + 1)
      .filter((line) => /^#\s+\d+\.\d+s\s+/.test(line));
    assert.equal(slowRows.length, 10);
    const durations = slowRows.map((line) => Number(line.match(/^#\s+(\d+\.\d+)s\s+/)?.[1]));
    assert.deepEqual(durations, [...durations].sort((a, b) => b - a));

    const verboseRun = await runRunner(["--verbose", passRel], {}, syntheticRunnerOptions([passResult(passRel, "passes")]));
    const verbosePlain = stripAnsi(verboseRun.stdout);
    assert.equal(verboseRun.status, 0, verboseRun.stderr || verboseRun.stdout);
    assert.match(verbosePlain, /^# Slowest files$/m);
    assert.match(verbosePlain, /^# Slowest tests$/m);
    assert.match(verboseRun.stdout, new RegExp(`${ansi}#\\s+\\d+\\.\\d+s\\s+${escapeRegex(passRel)}`));

    const failRun = await runRunner([failRel], {}, syntheticRunnerOptions([failResult(failRel)]));
    const failPlain = stripAnsi(failRun.stdout);
    assert.equal(failRun.status, 1, failRun.stderr || failRun.stdout);
    assert.match(failRun.stdout, coloredFailRegex);
    assert.match(failPlain, new RegExp(`^FAIL ${escapeRegex(failRel)}   failed=1   total=1   durationMs=\\d+$`, "m"));
    assert.match(failPlain, /not ok\s+\d+\s+-\s+fails/m);
    assert.match(failPlain, /::error file=/m);
    assert.match(failPlain, new RegExp(`::error file=${escapeRegex(failRel)},line=7,col=3,title=fails::`));
    assert.match(failPlain, /boom/);
  });

  it("reports over-budget production budget violations loudly", async () => {
    const rel = "test/contracts/smoke/production.test.ts";
    const run = await runRunner([rel], {}, syntheticRunnerOptions([passResult(rel, "contract+smoke production", 60001)]));
    const plain = stripAnsi(run.stdout);

    assert.equal(run.status, 1, run.stderr || run.stdout);
    assert.match(plain, /budget/i);
    assert.match(plain, new RegExp(escapeRegex(rel)));
  });
});