#!/usr/bin/env node
import { spawnSync } from 'node:child_process';
import { mkdtempSync, mkdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { performance } from 'node:perf_hooks';

const scriptDir = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(scriptDir, '..');
const cliPath = path.join(repoRoot, 'dist', 'bundle', 'cli.js');
const caps = [32, 48, 64, 96, 128, 192, 256, 384, 512];
const usage = 'Usage: node scripts/bench-status-summary.mjs --command <status-summary|opened|both> --json [--files <N> | --sweep <comma-separated Ns>] [--baseline-out <path>] [--probe-timeout-ms <N>] [--max-total-ms <N>]';

function failUsage(detail) {
  console.error(detail);
  console.error(usage);
  process.exit(1);
}

function parsePositiveInteger(value, flagName) {
  const parsedValue = Number.parseInt(value, 10);
  if (!Number.isInteger(parsedValue) || parsedValue < 1) {
    failUsage(`Invalid ${flagName} value: ${value}`);
  }
  return parsedValue;
}

function parseArgs(argv) {
  const result = {
    command: null,
    files: null,
    sweep: null,
    json: false,
    baselineOut: null,
    probeTimeoutMs: 60000,
    maxTotalMs: 300000,
  };

  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index];
    if (arg === '--command') {
      if (index + 1 >= argv.length) {
        failUsage('Missing value for --command');
      }
      result.command = argv[index + 1];
      index += 1;
    } else if (arg === '--files') {
      if (index + 1 >= argv.length) {
        failUsage('Missing value for --files');
      }
      result.files = argv[index + 1];
      index += 1;
    } else if (arg === '--sweep') {
      if (index + 1 >= argv.length) {
        failUsage('Missing value for --sweep');
      }
      result.sweep = argv[index + 1];
      index += 1;
    } else if (arg === '--json') {
      result.json = true;
    } else if (arg === '--baseline-out') {
      if (index + 1 >= argv.length) {
        failUsage('Missing value for --baseline-out');
      }
      result.baselineOut = argv[index + 1];
      index += 1;
    } else if (arg === '--probe-timeout-ms') {
      if (index + 1 >= argv.length) {
        failUsage('Missing value for --probe-timeout-ms');
      }
      result.probeTimeoutMs = parsePositiveInteger(argv[index + 1], 'probe-timeout-ms');
      index += 1;
    } else if (arg === '--max-total-ms') {
      if (index + 1 >= argv.length) {
        failUsage('Missing value for --max-total-ms');
      }
      result.maxTotalMs = parsePositiveInteger(argv[index + 1], 'max-total-ms');
      index += 1;
    } else if (arg.startsWith('--')) {
      failUsage(`Unknown flag: ${arg}`);
    } else {
      failUsage(`Unexpected argument: ${arg}`);
    }
  }

  if (!result.command) {
    failUsage('Missing required flag: --command');
  }
  if (!result.json) {
    failUsage('Missing required flag: --json');
  }
  if (result.files !== null && result.sweep !== null) {
    failUsage('Flags --files and --sweep are mutually exclusive');
  }
  if (result.files === null && result.sweep === null) {
    failUsage('Missing required flag: --files or --sweep');
  }

  if (result.files !== null) {
    const parsedFiles = parsePositiveInteger(result.files, 'files');
    result.files = parsedFiles;
  } else {
    const sweepValues = result.sweep
      .split(',')
      .map((entry) => entry.trim())
      .filter((entry) => entry.length > 0);
    if (sweepValues.length === 0) {
      failUsage('Invalid --sweep value');
    }
    result.sweep = sweepValues.map((entry) => parsePositiveInteger(entry, 'sweep'));
  }

  if (!['status-summary', 'opened', 'both'].includes(result.command)) {
    failUsage(`Unsupported --command: ${result.command}`);
  }

  return result;
}

function buildBundle() {
  const result = spawnSync(process.execPath, ['scripts/bundle.mjs'], {
    cwd: repoRoot,
    stdio: ['ignore', 'pipe', 'pipe'],
    encoding: 'utf8',
  });
  if (result.error) {
    throw new Error(`Failed to start bundle build: ${result.error.message}`);
  }
  if (result.status !== 0) {
    const detail = (result.stderr || result.stdout || '').trim();
    throw new Error(`Bundle build failed: ${detail || 'unknown error'}`);
  }
}

function makeFixtureRepo(fileCount) {
  const rootPath = mkdtempSync(path.join(tmpdir(), 'bench-status-summary-'));
  const initResult = spawnSync('git', ['init'], {
    cwd: rootPath,
    stdio: ['ignore', 'pipe', 'pipe'],
    encoding: 'utf8',
  });
  if (initResult.error) {
    throw new Error(`Failed to initialize fixture git repo: ${initResult.error.message}`);
  }
  if (initResult.status !== 0) {
    throw new Error(`Failed to initialize fixture git repo: ${initResult.stderr || initResult.stdout || 'unknown error'}`);
  }

  const cliInitResult = spawnSync(process.execPath, [cliPath, 'init'], {
    cwd: rootPath,
    stdio: ['ignore', 'pipe', 'pipe'],
    encoding: 'utf8',
  });
  if (cliInitResult.error) {
    throw new Error(`Failed to run CLI init in fixture repo: ${cliInitResult.error.message}`);
  }
  if (cliInitResult.status !== 0) {
    throw new Error(`Failed to run CLI init in fixture repo: ${cliInitResult.stderr || cliInitResult.stdout || 'unknown error'}`);
  }

  for (let index = 0; index < fileCount; index += 1) {
    const parts = [];
    for (let depth = 0; depth < 13; depth += 1) {
      parts.push(`component${String(depth).padStart(4, '0')}`);
    }
    const relPath = `${parts.join('/')}/file-${index.toString(36)}.txt`;
    const fullPath = path.join(rootPath, relPath);
    mkdirSync(path.dirname(fullPath), { recursive: true });
    writeFileSync(fullPath, `${index}\n`, 'utf8');
  }

  return rootPath;
}

function getCliArgs(mode) {
  return mode === 'status-summary' ? ['status', '-s'] : ['opened'];
}

function runProbe(mode, fixtureRoot, probeTimeoutMs) {
  const cliArgs = getCliArgs(mode);
  for (const cap of caps) {
    const first = runSingleProbe(mode, fixtureRoot, cap, cliArgs, probeTimeoutMs);
    if (first.exitCode !== 0 || first.timedOut) {
      continue;
    }

    const timings = [first.duration];
    let failed = false;
    for (let repeat = 0; repeat < 3; repeat += 1) {
      const next = runSingleProbe(mode, fixtureRoot, cap, cliArgs, probeTimeoutMs);
      if (next.exitCode !== 0 || next.timedOut) {
        failed = true;
        break;
      }
      timings.push(next.duration);
    }

    if (failed) {
      continue;
    }

    const sortedTimings = [...timings].sort((left, right) => left - right);
    const medianWallMs = Number(sortedTimings[Math.floor(sortedTimings.length / 2)].toFixed(3));
    return {
      command: mode,
      files: null,
      minPassingCapMb: cap,
      medianWallMs,
    };
  }

  throw new Error(`No passing memory cap found for ${mode}`);
}

function runSingleProbe(mode, fixtureRoot, cap, cliArgs, probeTimeoutMs) {
  const start = performance.now();
  const result = spawnSync(process.execPath, ['--max-old-space-size=' + cap, cliPath, ...cliArgs], {
    cwd: fixtureRoot,
    stdio: ['ignore', 'ignore', 'pipe'],
    encoding: 'utf8',
    timeout: probeTimeoutMs,
  });
  const duration = performance.now() - start;
  const exitCode = result.status ?? 1;
  if (result.error) {
    if (result.error.code === 'ETIMEDOUT') {
      return {
        exitCode,
        duration,
        stderr: result.stderr || '',
        timedOut: true,
      };
    }
    throw new Error(`Probe command failed to start for ${mode}: ${result.error.message}`);
  }
  return {
    exitCode,
    duration,
    stderr: result.stderr || '',
    timedOut: false,
  };
}

function writeBaseline(pathValue, payload) {
  const resolvedPath = path.resolve(pathValue);
  mkdirSync(path.dirname(resolvedPath), { recursive: true });
  writeFileSync(resolvedPath, `${JSON.stringify(payload, null, 2)}\n`, 'utf8');
}

function main() {
  const options = parseArgs(process.argv.slice(2));
  const startedAt = performance.now();

  try {
    buildBundle();

    if (options.sweep !== null) {
      const sweepValues = [...options.sweep].sort((left, right) => left - right);
      const modes = options.command === 'both' ? ['status-summary', 'opened'] : [options.command];
      const resultsByMode = new Map(modes.map((mode) => [mode, []]));
      const emittedResults = [];

      for (const files of sweepValues) {
        if (performance.now() - startedAt > options.maxTotalMs) {
          throw new Error(`Sweep exceeded maximum total runtime of ${options.maxTotalMs} ms`);
        }

        let fixtureRoot = null;
        try {
          fixtureRoot = makeFixtureRepo(files);
          for (const mode of modes) {
            const result = runProbe(mode, fixtureRoot, options.probeTimeoutMs);
            result.files = files;
            resultsByMode.get(mode).push(result);
            emittedResults.push(result);
          }
        } finally {
          if (fixtureRoot) {
            rmSync(fixtureRoot, { recursive: true, force: true });
          }
        }
      }

      for (const result of emittedResults) {
        console.log(JSON.stringify(result));
      }

      if (options.baselineOut) {
        const baselinePayload = Object.fromEntries([...resultsByMode.entries()].map(([mode, results]) => [mode, results]));
        writeBaseline(options.baselineOut, baselinePayload);
      }
      return;
    }

    let fixtureRoot = null;
    try {
      fixtureRoot = makeFixtureRepo(options.files);

      const modes = options.command === 'both' ? ['status-summary', 'opened'] : [options.command];
      const results = [];
      for (const mode of modes) {
        const result = runProbe(mode, fixtureRoot, options.probeTimeoutMs);
        result.files = options.files;
        results.push(result);
      }

      for (const result of results) {
        console.log(JSON.stringify(result));
      }

      if (options.baselineOut) {
        const baselinePayload = Object.fromEntries(results.map((result) => [result.command, result]));
        writeBaseline(options.baselineOut, baselinePayload);
      }
    } finally {
      if (fixtureRoot) {
        rmSync(fixtureRoot, { recursive: true, force: true });
      }
    }
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    console.error(message);
    process.exit(1);
  }
}

main();
