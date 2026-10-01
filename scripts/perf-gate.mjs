import * as fs from 'node:fs';
import * as os from 'node:os';
import * as path from 'node:path';
import { spawn } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { isRuntimeFunction, isRuntimeNumber, isRuntimeString } from "./runtime-type.mjs";

// The gate runs the full precompiled suite once per side, so its floor is two
// suite runs plus two builds. Keep this aligned with the allowance the repo
// already grants this same command in finishCheckTimeoutMs, which is 600_000ms
// for a direct `node scripts/perf-gate.mjs` invocation. A ceiling below that
// makes the gate abort itself before the harness would ever stop it.
const MAX_GATE_MS = 600_000;
const CLEANUP_RESERVE_MS = 15_000;

export function npmCommand(platform = process.platform, nodeExecutable = process.execPath, hostPath = path) {
  const commandPath = platform === 'win32' ? path.win32 : hostPath;

  if (platform === 'win32') {
    return {
      executable: nodeExecutable,
      args: [commandPath.join(commandPath.dirname(nodeExecutable), 'node_modules', 'npm', 'bin', 'npm-cli.js')],
    };
  }

  return { executable: 'npm', args: [] };
}

export function sdCommand(platform = process.platform, nodeExecutable = process.execPath, shimPath = 'sd') {
  if (platform === 'win32') {
    const shimDirectory = path.win32.dirname(shimPath);
    return {
      executable: nodeExecutable,
      args: [path.win32.join(shimDirectory, 'node_modules', 'soda', 'dist', 'cli.js')],
    };
  }

  return { executable: 'sd', args: [] };
}

export function parseElapsedMs(text) {
  const parsed = JSON.parse(text);
  const elapsedMs = Number(parsed.elapsedMs);

  if (!Number.isFinite(elapsedMs)) {
    throw new Error(`Invalid elapsedMs: ${parsed.elapsedMs}`);
  }

  return elapsedMs;
}

export function conservativeInterval(values) {
  if (!Array.isArray(values) || values.length === 0) {
    throw new Error('conservativeInterval requires at least one number');
  }

  const numbers = values.map((value) => Number(value));

  if (numbers.some((value) => !Number.isFinite(value))) {
    throw new Error('conservativeInterval requires finite numbers');
  }

  return {
    lower: Math.min(...numbers),
    upper: Math.max(...numbers),
    method: 'min-max',
  };
}

function summarizeDistribution(values) {
  const sorted = [...values].sort((left, right) => left - right);
  const middle = Math.floor(sorted.length / 2);
  const median = sorted.length === 0
    ? null
    : sorted.length % 2 === 1
      ? sorted[middle]
      : (sorted[middle - 1] + sorted[middle]) / 2;

  return {
    values: [...values],
    count: values.length,
    min: sorted.length === 0 ? null : sorted[0],
    max: sorted.length === 0 ? null : sorted[sorted.length - 1],
    mean: sorted.length === 0 ? null : values.reduce((sum, value) => sum + value, 0) / values.length,
    median,
  };
}

function validateAnalysisOptions({ mode, threshold, minPairs }) {
  if (mode !== 'characterization' && mode !== 'enforcement') {
    throw new Error('mode must be characterization or enforcement');
  }

  if (threshold !== null && threshold !== undefined) {
    if (!Number.isFinite(Number(threshold)) || Number(threshold) <= 0) {
      throw new Error('threshold must be a positive finite number');
    }
  }

  if (minPairs !== null && minPairs !== undefined) {
    if (!Number.isInteger(Number(minPairs)) || Number(minPairs) <= 0) {
      throw new Error('minPairs must be a positive integer');
    }
  }

  if (mode === 'enforcement' && (threshold === null || threshold === undefined)) {
    throw new Error('enforcement mode requires an explicit threshold');
  }

  if (mode === 'enforcement' && (minPairs === null || minPairs === undefined)) {
    throw new Error('enforcement mode requires an explicit minPairs');
  }
}

export function analyzePairedObservations(observations, options = {}) {
  if (!Array.isArray(observations)) {
    throw new Error('observations must be an array');
  }

  const mode = options.mode ?? 'characterization';
  const threshold = options.threshold ?? null;
  const minPairs = options.minPairs ?? null;
  validateAnalysisOptions({ mode, threshold, minPairs });

  const pairs = observations.map((observation) => {
    if (!observation || !Object.hasOwn(observation, 'base') || !Object.hasOwn(observation, 'candidate')) {
      throw new Error('each observation must contain base and candidate');
    }

    const base = extractElapsedMs(observation.base);
    const candidate = extractElapsedMs(observation.candidate);

    if (base <= 0 || candidate <= 0) {
      throw new Error('paired observations must contain positive elapsedMs values');
    }

    return observation;
  });
  const baseValues = pairs.map((pair) => extractElapsedMs(pair.base));
  const candidateValues = pairs.map((pair) => extractElapsedMs(pair.candidate));
  const ratios = pairs.map((pair) => extractElapsedMs(pair.candidate) / extractElapsedMs(pair.base));
  const deltas = pairs.map((pair) => extractElapsedMs(pair.candidate) - extractElapsedMs(pair.base));
  const ratioInterval = ratios.length > 0 ? conservativeInterval(ratios) : null;
  const deltaInterval = deltas.length > 0 ? conservativeInterval(deltas) : null;
  const enoughPairs = minPairs !== null && minPairs !== undefined && pairs.length >= minPairs;

  let status = 'inconclusive';
  let reason = 'characterization-does-not-enforce';

  if (mode === 'enforcement') {
    if (!enoughPairs) {
      reason = 'insufficient-paired-observations';
    } else if (ratioInterval.upper <= threshold) {
      status = 'pass';
      reason = 'paired-interval-within-threshold';
    } else if (ratioInterval.lower > threshold) {
      status = 'regression';
      reason = 'paired-interval-exceeds-threshold';
    } else {
      reason = 'paired-interval-overlaps-threshold';
    }
  }

  return {
    status,
    mode,
    reason,
    pairCount: pairs.length,
    minPairs,
    threshold,
    evidence: {
      observations: pairs,
      base: summarizeDistribution(baseValues),
      candidate: summarizeDistribution(candidateValues),
      paired: {
        ratios,
        deltas,
        ratioInterval,
        deltaInterval,
      },
      threshold,
    },
  };
}

export function selectEntryForCwd(entries, cwd) {
  const resolvedCwd = path.resolve(cwd);

  return (
    entries.find((entry) => {
      if (!entry || !isRuntimeString(entry.path)) {
        return false;
      }

      const resolvedEntry = path.resolve(entry.path);

      if (process.platform === 'win32') {
        return resolvedEntry.toLowerCase() === resolvedCwd.toLowerCase();
      }

      return resolvedEntry === resolvedCwd;
    }) ?? null
  );
}

export function resolveGateConfig(argv = []) {
  const config = {
    base: null,
    runs: 1,
    warmups: 0,
    concurrency: 8,
    maxMs: MAX_GATE_MS,
    mode: 'characterization',
    threshold: null,
    minPairs: null,
  };

  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index];

    if (arg === '--base') {
      const value = argv[index + 1];

      if (value === undefined || value.startsWith('--')) {
        throw new Error('Missing value for --base');
      }

      config.base = value;
      index += 1;
      continue;
    }

    if (arg === '--runs') {
      const value = argv[index + 1];

      if (value === undefined || value.startsWith('--')) {
        throw new Error('Missing value for --runs');
      }

      const runs = Number(value);

      if (!Number.isInteger(runs) || runs <= 0) {
        throw new Error('Invalid value for --runs');
      }

      config.runs = runs;
      index += 1;
      continue;
    }

    if (arg === '--warmups') {
      const value = argv[index + 1];

      if (value === undefined || value.startsWith('--')) {
        throw new Error('Missing value for --warmups');
      }

      const warmups = Number(value);

      if (!Number.isInteger(warmups) || warmups < 0) {
        throw new Error('Invalid value for --warmups');
      }

      config.warmups = warmups;
      index += 1;
      continue;
    }

    if (arg === '--threshold' || arg === '--tolerance') {
      const value = argv[index + 1];

      if (value === undefined || value.startsWith('--')) {
        throw new Error(`Missing value for ${arg}`);
      }

      const threshold = Number(value);

      if (!Number.isFinite(threshold) || threshold <= 0) {
        throw new Error(`Invalid value for ${arg}; must be a positive finite number`);
      }

      config.threshold = threshold;
      index += 1;
      continue;
    }

    if (arg === '--mode') {
      const value = argv[index + 1];

      if (value === undefined || value.startsWith('--')) {
        throw new Error('Missing value for --mode');
      }

      if (value !== 'characterization' && value !== 'enforcement') {
        throw new Error('Invalid value for --mode');
      }

      config.mode = value;
      index += 1;
      continue;
    }

    if (arg === '--min-pairs') {
      const value = argv[index + 1];

      if (value === undefined || value.startsWith('--')) {
        throw new Error('Missing value for --min-pairs');
      }

      const minPairs = Number(value);

      if (!Number.isInteger(minPairs) || minPairs <= 0) {
        throw new Error('Invalid value for --min-pairs; must be a positive integer');
      }

      config.minPairs = minPairs;
      index += 1;
      continue;
    }

    if (arg === '--concurrency') {
      const value = argv[index + 1];

      if (value === undefined || value.startsWith('--')) {
        throw new Error('Missing value for --concurrency');
      }

      const concurrency = Number(value);

      if (!Number.isInteger(concurrency) || concurrency <= 0) {
        throw new Error('Invalid value for --concurrency');
      }

      config.concurrency = concurrency;
      index += 1;
      continue;
    }

    if (arg === '--max-ms') {
      const value = argv[index + 1];

      if (value === undefined || value.startsWith('--')) {
        throw new Error('Missing value for --max-ms');
      }

      const maxMs = Number(value);

      if (!Number.isInteger(maxMs) || maxMs <= CLEANUP_RESERVE_MS || maxMs > MAX_GATE_MS) {
        throw new Error(`Invalid value for --max-ms; must be greater than ${CLEANUP_RESERVE_MS} and at most ${MAX_GATE_MS}`);
      }

      config.maxMs = maxMs;
      index += 1;
      continue;
    }
  }

  validateAnalysisOptions(config);
  return config;
}

function runProcess(executable, args, options = {}) {
  return new Promise((resolve, reject) => {
    const timeoutMs = options.timeoutMs ?? 300_000;
    const child = spawn(executable, args, {
      cwd: options.cwd,
      stdio: ['ignore', 'pipe', 'pipe'],
      signal: AbortSignal.timeout(timeoutMs),
    });

    let stdout = '';
    let stderr = '';

    child.stdout.setEncoding('utf8');
    child.stderr.setEncoding('utf8');

    child.stdout.on('data', (chunk) => {
      stdout += chunk;
    });

    child.stderr.on('data', (chunk) => {
      stderr += chunk;
    });

    child.on('error', (error) => {
      if (error?.name === 'AbortError') {
        reject(new Error(`[${executable}] exceeded ${timeoutMs}ms`));
        return;
      }
      reject(error);
    });

    child.on('close', (code) => {
      if (code === 0) {
        resolve({ stdout, stderr });
        return;
      }

      reject(new Error(`[${executable}] exited with code ${code}: ${stderr || stdout}`));
    });
  });
}

function remainingBudget(deadline) {
  const remaining = deadline - Date.now();
  if (remaining <= 0) {
    throw new Error(`Performance gate exceeded ${MAX_GATE_MS}ms`);
  }
  return remaining;
}

export function createDefaultAdapters() {
  return {
    async resolveBaseline(baseOrOptions = {}, deadline = Date.now() + 300_000) {
      const isString = isRuntimeString(baseOrOptions);
      const base = isString ? baseOrOptions : baseOrOptions.base ?? null;
      const initialCwd = isString ? process.cwd() : baseOrOptions.cwd ?? process.cwd();
      const repoRoot = path.resolve(initialCwd);

      const rootResult = await runProcess('git', ['rev-parse', '--show-toplevel'], {
        cwd: repoRoot,
        timeoutMs: remainingBudget(deadline),
      });
      const resolvedRepoRoot = path.resolve(rootResult.stdout.trim() || repoRoot);

      if (base) {
        const result = await runProcess('git', ['rev-parse', base], {
          cwd: resolvedRepoRoot,
          timeoutMs: remainingBudget(deadline),
        });
        return {
          base: result.stdout.trim(),
          repoRoot: resolvedRepoRoot,
        };
      }

      let command = sdCommand();
      if (process.platform === 'win32') {
        const whereResult = await runProcess('where.exe', ['sd'], {
          cwd: resolvedRepoRoot,
          timeoutMs: remainingBudget(deadline),
        });
        const shimPath = whereResult.stdout
          .split(/\r?\n/)
          .map((line) => line.trim())
          .find((line) => line.length > 0);
        if (!shimPath) {
          throw new Error('Unable to locate the sd executable');
        }
        command = sdCommand(process.platform, process.execPath, shimPath);
      }
      const diagnoseResult = await runProcess(command.executable, [...command.args, 'sidequest', 'diagnose'], {
        cwd: resolvedRepoRoot,
        timeoutMs: remainingBudget(deadline),
      });
      const parsed = JSON.parse(diagnoseResult.stdout);
      const entries = Array.isArray(parsed)
        ? parsed
        : Array.isArray(parsed?.data)
          ? parsed.data
          : Array.isArray(parsed?.entries)
            ? parsed.entries
            : Array.isArray(parsed?.sidequests)
              ? parsed.sidequests
              : [];

      const entry = selectEntryForCwd(entries, process.cwd());

      if (!entry || !isRuntimeString(entry.originTip) || entry.originTip.length === 0) {
        const currentCwd = path.resolve(process.cwd());
        throw new Error(`Unable to resolve baseline from sidequest diagnose output for ${currentCwd}`);
      }

      return {
        base: entry.originTip,
        repoRoot: path.resolve(entry.repoRoot ?? resolvedRepoRoot),
      };
    },

    async provisionBaseline(resolvedBaseline, deadline = Date.now() + 300_000) {
      const repoRoot = path.resolve(resolvedBaseline?.repoRoot ?? process.cwd());
      const base = resolvedBaseline?.base ?? resolvedBaseline;
      const directory = fs.mkdtempSync(path.join(os.tmpdir(), 'sd-perfgate-'));
      const npm = npmCommand();
      let worktreeAdded = false;

      try {
        await runProcess('git', ['-c', 'soda.gitInterlock.allow=true', 'worktree', 'add', '--detach', directory, base], {
          cwd: repoRoot,
          timeoutMs: remainingBudget(deadline),
        });
        worktreeAdded = true;
        const candidateDirectory = path.resolve(process.cwd());
        const candidateLock = path.join(candidateDirectory, 'package-lock.json');
        const baselineLock = path.join(directory, 'package-lock.json');
        const candidateNodeModules = path.join(candidateDirectory, 'node_modules');
        const baselineNodeModules = path.join(directory, 'node_modules');
        const canReuseDependencies = fs.existsSync(candidateNodeModules)
          && fs.existsSync(candidateLock)
          && fs.existsSync(baselineLock)
          && fs.readFileSync(candidateLock).equals(fs.readFileSync(baselineLock));
        if (canReuseDependencies) {
          fs.symlinkSync(
            candidateNodeModules,
            baselineNodeModules,
            process.platform === 'win32' ? 'junction' : 'dir',
          );
        } else {
          await runProcess(npm.executable, [...npm.args, 'ci'], {
            cwd: directory,
            timeoutMs: remainingBudget(deadline),
          });
        }
        return {
          base,
          directory,
          repoRoot,
        };
      } catch (error) {
        let rollbackError = null;

        if (worktreeAdded) {
          try {
            await runProcess('git', ['-c', 'soda.gitInterlock.allow=true', 'worktree', 'remove', '--force', directory], {
              cwd: repoRoot,
              timeoutMs: remainingBudget(deadline),
            });
          } catch (rollbackFailure) {
            rollbackError = rollbackFailure;
          }
        }

        fs.rmSync(directory, { recursive: true, force: true });

        if (rollbackError) {
          const primaryError = error instanceof Error ? error : new Error(String(error));
          const rollbackMessage = rollbackError instanceof Error ? rollbackError.message : String(rollbackError);
          throw new AggregateError(
            [primaryError, rollbackError],
            `${primaryError.message}; rollback: ${rollbackMessage}`,
          );
        }

        throw error instanceof Error ? error : new Error(String(error));
      }
    },

    async buildSide(side, directory, deadline = Date.now() + 300_000) {
      const resolvedDirectory = path.resolve(directory);
      const npm = npmCommand();
      await runProcess(npm.executable, [...npm.args, 'run', 'build:src'], {
        cwd: resolvedDirectory,
        timeoutMs: remainingBudget(deadline),
      });
      await runProcess(npm.executable, [...npm.args, 'run', 'prepare-tests'], {
        cwd: resolvedDirectory,
        timeoutMs: remainingBudget(deadline),
      });
      return { side, directory: resolvedDirectory };
    },

    async measureSide(side, directory, concurrency, deadline = Date.now() + 300_000) {
      const resolvedDirectory = path.resolve(directory);
      const reportDirectory = fs.mkdtempSync(path.join(os.tmpdir(), 'sd-perfgate-report-'));
      const reportPath = path.join(reportDirectory, `${side}.json`);

      try {
        await runProcess('node', [path.join(resolvedDirectory, 'test-results', 'compiled', 'test', 'run.mjs'), '--precompiled', '--concurrency', String(concurrency), '--report', reportPath], {
          cwd: resolvedDirectory,
          timeoutMs: remainingBudget(deadline),
        });
        const reportText = fs.readFileSync(reportPath, 'utf8');
        return parseElapsedMs(reportText);
      } finally {
        fs.rmSync(reportDirectory, { recursive: true, force: true });
      }
    },

    async cleanup(provisioned, deadline = Date.now() + 300_000) {
      const directory = provisioned?.directory ? path.resolve(provisioned.directory) : null;
      const repoRoot = provisioned?.repoRoot ? path.resolve(provisioned.repoRoot) : null;

      if (!directory || !repoRoot) {
        return { removed: true };
      }

      let removalError = null;

      try {
        await runProcess('git', ['-c', 'soda.gitInterlock.allow=true', 'worktree', 'remove', '--force', directory], {
          cwd: repoRoot,
          timeoutMs: remainingBudget(deadline),
        });
      } catch (error) {
        removalError = error;
      }

      let registryEntry = false;

      try {
        const worktreeList = await runProcess('git', ['-c', 'soda.gitInterlock.allow=true', 'worktree', 'list', '--porcelain'], {
          cwd: repoRoot,
          timeoutMs: remainingBudget(deadline),
        });
        registryEntry = worktreeList.stdout.split(/\r?\n/).some((line) => {
          if (!line.startsWith('worktree ')) {
            return false;
          }

          const worktreePath = path.resolve(line.slice('worktree '.length).trim());
          return worktreePath === directory;
        });
      } catch {
        registryEntry = true;
      }

      if (fs.existsSync(directory)) {
        fs.rmSync(directory, { recursive: true, force: true });
      }

      const directoryRemoved = !fs.existsSync(directory);
      const removed = !removalError && !registryEntry && directoryRemoved;

      return {
        removed,
        error: removalError ?? (registryEntry || !directoryRemoved ? new Error('Cleanup verification failed') : null),
      };
    },
  };
}

export async function runGate({
  config,
  resolveBaseline,
  provisionBaseline,
  buildSide,
  measureSide,
  cleanup,
  logger,
}) {
  const gateConfig = config ?? resolveGateConfig([]);
  const log = isRuntimeFunction(logger) ? logger : (line) => {
    console.log(line);
  };
  const baselineResolver = resolveBaseline ?? createDefaultAdapters().resolveBaseline;
  const provisioner = provisionBaseline ?? createDefaultAdapters().provisionBaseline;
  const builder = buildSide ?? createDefaultAdapters().buildSide;
  const measurer = measureSide ?? createDefaultAdapters().measureSide;
  const cleanupAdapter = cleanup ?? createDefaultAdapters().cleanup;
  const operationDeadline = Date.now() + Math.min(gateConfig.maxMs ?? MAX_GATE_MS, MAX_GATE_MS);
  const workDeadline = operationDeadline - CLEANUP_RESERVE_MS;
  const analysisMode = gateConfig.mode ?? 'characterization';
  const analysisThreshold = gateConfig.threshold ?? gateConfig.tolerance ?? null;
  const analysisMinPairs = gateConfig.minPairs ?? null;
  validateAnalysisOptions({
    mode: analysisMode,
    threshold: analysisThreshold,
    minPairs: analysisMinPairs,
  });

  let pullRequest = null;
  let cleanupResult = null;
  let provisioned = false;
  let mainError = null;
  let cleanupError = null;
  let cleanupRemoved = true;
  let cleanupDirectory = null;
  let analysis = null;

  try {
    const resolvedBaseline = await baselineResolver({ base: gateConfig.base, cwd: process.cwd() }, workDeadline);
    const provisionResult = await provisioner(resolvedBaseline, workDeadline);
    const candidateDirectory = path.resolve(process.cwd());
    const baseDirectory = isRuntimeString(provisionResult)
      ? provisionResult
      : provisionResult && isRuntimeString(provisionResult.directory)
        ? provisionResult.directory
        : candidateDirectory;

    provisioned = true;
    pullRequest = provisionResult;
    cleanupDirectory = isRuntimeString(provisionResult)
      ? path.resolve(provisionResult)
      : provisionResult && isRuntimeString(provisionResult.directory)
        ? path.resolve(provisionResult.directory)
        : null;

    await builder('base', baseDirectory, workDeadline);
    await builder('candidate', candidateDirectory, workDeadline);

    const measurePair = async (pairIndex) => {
      const sideConcurrency = Math.max(1, Math.floor(gateConfig.concurrency / 2));
      const firstSide = pairIndex % 2 === 0 ? 'base' : 'candidate';
      const secondSide = firstSide === 'base' ? 'candidate' : 'base';
      const first = await measurer(
        firstSide,
        firstSide === 'base' ? baseDirectory : candidateDirectory,
        sideConcurrency,
        workDeadline,
      );
      const second = await measurer(
        secondSide,
        secondSide === 'base' ? baseDirectory : candidateDirectory,
        sideConcurrency,
        workDeadline,
      );

      return {
        base: firstSide === 'base' ? first : second,
        candidate: firstSide === 'candidate' ? first : second,
      };
    };

    let pairIndex = 0;
    for (let warmup = 0; warmup < gateConfig.warmups; warmup += 1) {
      await measurePair(pairIndex);
      pairIndex += 1;
    }

    const observations = [];

    for (let run = 0; run < gateConfig.runs; run += 1) {
      observations.push(await measurePair(pairIndex));
      pairIndex += 1;
    }

    analysis = analyzePairedObservations(observations, {
      mode: analysisMode,
      threshold: analysisThreshold,
      minPairs: analysisMinPairs,
    });
    log(`SUITE-PERF status=${analysis.status} pairs=${analysis.pairCount} threshold=${analysis.threshold ?? 'unspecified'}`);
    log(`SUITE-PERF-EVIDENCE ${JSON.stringify(analysis.evidence)}`);
  } catch (error) {
    mainError = error;
  } finally {
    if (provisioned) {
      try {
        cleanupResult = await cleanupAdapter(pullRequest, operationDeadline);
        cleanupRemoved = cleanupResult?.removed !== false;
        if (!cleanupResult?.removed) {
          const suffix = cleanupDirectory ? ` ${cleanupDirectory}` : '';
          log(`SUITE-PERF-CLEANUP-FAILED${suffix}`);
        }
      } catch (error) {
        cleanupError = error;
        const suffix = cleanupDirectory ? ` ${cleanupDirectory}` : '';
        log(`SUITE-PERF-CLEANUP-FAILED${suffix}`);
      }
    }
  }

  if (mainError) {
    throw mainError;
  }

  if (cleanupError) {
    throw cleanupError;
  }

  if (!cleanupRemoved) {
    return {
      status: 'cleanup-failed',
      exitCode: 3,
      mode: analysis?.mode ?? analysisMode,
      reason: 'cleanup-verification-failed',
      pairCount: analysis?.pairCount ?? 0,
      minPairs: analysis?.minPairs ?? analysisMinPairs,
      threshold: analysis?.threshold ?? analysisThreshold,
      evidence: analysis?.evidence ?? null,
    };
  }

  const result = analysis ?? {
    status: 'inconclusive',
    mode: analysisMode,
    reason: 'no-analysis',
    pairCount: 0,
    minPairs: analysisMinPairs,
    threshold: analysisThreshold,
    evidence: null,
  };
  const exitCode = result.status === 'pass'
    ? 0
    : result.status === 'regression'
      ? 1
      : 2;

  return {
    ...result,
    exitCode,
  };
}

function extractElapsedMs(result) {
  if (isRuntimeNumber(result)) {
    return result;
  }

  if (result && isRuntimeNumber(result.elapsedMs)) {
    return result.elapsedMs;
  }

  throw new Error('Measurement result must be numeric or contain elapsedMs');
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const run = async () => {
    try {
      const config = resolveGateConfig(process.argv.slice(2));
      const adapters = createDefaultAdapters();
      const result = await runGate({
        config,
        resolveBaseline: adapters.resolveBaseline,
        provisionBaseline: adapters.provisionBaseline,
        buildSide: adapters.buildSide,
        measureSide: adapters.measureSide,
        cleanup: adapters.cleanup,
        logger: (line) => {
          console.log(line);
        },
      });
      process.exitCode = result.exitCode;
    } catch (error) {
      console.error(error instanceof Error ? error.message : error);
      process.exitCode = 1;
    }
  };

  run();
}
