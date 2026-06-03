// Cross-platform test runner — expands glob and passes files to node --test.
// Sandboxes HOME/USERPROFILE to a tmpdir so tests cannot read the developer's
// real ~/.soda/ state, mirroring CI exactly. Set SODA_TEST_REAL_HOME=1 to opt out.
//
// Avoids `node --test` worker subprocesses (their IPC pipe intermittently
// fails on Windows runners with deserialize errors). Uses node:test auto-start
// in a single process per file with a TAP reporter for the aggregate summary.
//
// Performance:
//   - Files run in parallel up to SODA_TEST_CONCURRENCY (default 8).
//   - Each file is invoked with --test-concurrency=true so node:test runs
//     describe blocks in parallel within the file (tests in a TestRepo are
//     isolated by per-test tmpdir + tmp HOME, so concurrency is safe).
//   - Files that show as "slow" are listed at the end so the worst offenders
//     are easy to optimize.
import { readdirSync, mkdtempSync, rmSync } from "node:fs";
import { tmpdir, cpus } from "node:os";
import { join } from "node:path";
import { minimatch } from "minimatch";
import { spawn } from "node:child_process";

const pattern = process.argv[2] || "test/**/*.test.ts";
const baseDir = pattern.split(/[/\\]/)[0] || ".";
const allFiles = readdirSync(baseDir, { recursive: true })
  .map((f) => join(baseDir, f).split("\\").join("/"))
  .filter((f) => minimatch(f, pattern));

if (allFiles.length === 0) {
  console.error(`No test files found matching: ${pattern}`);
  process.exit(1);
}

const sandboxHome = process.env.SODA_TEST_REAL_HOME
  ? null
  : mkdtempSync(join(tmpdir(), "soda-test-home-"));

const env = { ...process.env };
if (sandboxHome) {
  env.HOME = sandboxHome;
  env.USERPROFILE = sandboxHome;
  env.LOCALAPPDATA = join(sandboxHome, "AppData", "Local");
}

const defaultConcurrency = Math.min(cpus().length, 8);
const fileConcurrency = parseInt(process.env.SODA_TEST_CONCURRENCY ?? String(defaultConcurrency), 10);

/** Run one file as a child process; resolve with parsed totals. */
function runFile(file) {
  return new Promise((resolve) => {
    const startedAt = Date.now();
    const child = spawn(
      process.execPath,
      ["--import", "tsx", "--test-reporter=tap", "--test-concurrency=true", file],
      { env, stdio: ["ignore", "pipe", "inherit"] },
    );
    let stdout = "";
    child.stdout.setEncoding("utf8");
    child.stdout.on("data", (chunk) => {
      stdout += chunk;
    });
    child.on("close", (code) => {
      const tests = parseInt((stdout.match(/^# tests (\d+)/m) ?? [])[1] ?? "0", 10);
      const pass = parseInt((stdout.match(/^# pass (\d+)/m) ?? [])[1] ?? "0", 10);
      const fail = parseInt((stdout.match(/^# fail (\d+)/m) ?? [])[1] ?? "0", 10);
      const skipped = parseInt((stdout.match(/^# skipped (\d+)/m) ?? [])[1] ?? "0", 10);
      resolve({
        file,
        stdout,
        code,
        tests,
        pass,
        fail,
        skipped,
        durationMs: Date.now() - startedAt,
      });
    });
  });
}

let exitCode = 0;
let totalTests = 0;
let totalPass = 0;
let totalFail = 0;
let totalSkip = 0;
const failedFiles = [];
const results = [];
const startedAt = Date.now();

try {
  // Bounded worker pool: keep `fileConcurrency` files in flight at all times.
  const queue = [...allFiles];
  let running = 0;

  await new Promise((resolveAll) => {
    const tryStart = () => {
      while (running < fileConcurrency && queue.length > 0) {
        const file = queue.shift();
        running++;
        runFile(file).then((r) => {
          results.push(r);
          process.stdout.write(r.stdout);
          totalTests += r.tests;
          totalPass += r.pass;
          totalFail += r.fail;
          totalSkip += r.skipped;
          if (r.code !== 0 && r.fail === 0) {
            totalFail += 1;
          }
          if (r.code !== 0) {
            failedFiles.push(r.file);
          }
          running--;
          if (queue.length === 0 && running === 0) {
            resolveAll();
          } else {
            tryStart();
          }
        });
      }
    };
    tryStart();
  });

  const elapsed = ((Date.now() - startedAt) / 1000).toFixed(1);
  console.log(`\n# AGGREGATE: tests ${totalTests} | pass ${totalPass} | fail ${totalFail} | skip ${totalSkip} | wall ${elapsed}s | concurrency ${fileConcurrency}`);

  // Surface the slowest files so optimisation targets are obvious.
  const slow = [...results].sort((a, b) => b.durationMs - a.durationMs).slice(0, 5);
  if (slow.length) {
    console.log("# Slowest files:");
    for (const r of slow) {
      console.log(`#   ${(r.durationMs / 1000).toFixed(1)}s  ${r.file}  (${r.tests} tests)`);
    }
  }

  if (failedFiles.length) {
    console.log(`# Failed files:\n${failedFiles.map((f) => `#   ${f}`).join("\n")}`);
    exitCode = 1;
  }
} finally {
  if (sandboxHome) {
    rmSync(sandboxHome, { recursive: true, force: true });
  }
}
process.exit(exitCode);
