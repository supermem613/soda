import * as path from 'node:path';

export function parseElapsedMs(text) {
  const parsed = JSON.parse(text);
  const elapsedMs = Number(parsed.elapsedMs);

  if (!Number.isFinite(elapsedMs)) {
    throw new Error(`Invalid elapsedMs: ${parsed.elapsedMs}`);
  }

  return elapsedMs;
}

export function minSample(nums) {
  if (!Array.isArray(nums) || nums.length === 0) {
    throw new Error('minSample requires at least one number');
  }

  const values = nums.map((num) => Number(num));
  const minValue = Math.min(...values);

  if (!Number.isFinite(minValue)) {
    throw new Error('minSample requires finite numbers');
  }

  return minValue;
}

export function decideRegression({ baseMin, candMin, tolerance }) {
  const base = Number(baseMin);
  const candidate = Number(candMin);
  const limit = Number(tolerance);

  if (!Number.isFinite(base) || base <= 0) {
    throw new Error('baseMin must be a positive finite number');
  }

  if (!Number.isFinite(candidate) || candidate <= 0) {
    throw new Error('candMin must be a positive finite number');
  }

  if (!Number.isFinite(limit) || limit <= 0) {
    throw new Error('tolerance must be a positive finite number');
  }

  const ratio = candidate / base;

  return {
    baseMin: base,
    candMin: candidate,
    ratio,
    tolerance: limit,
    regressed: ratio > limit,
  };
}

export function selectEntryForCwd(entries, cwd) {
  const resolvedCwd = path.resolve(cwd);

  return (
    entries.find((entry) => {
      if (!entry || typeof entry.path !== 'string') {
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
    runs: 3,
    warmups: 1,
    tolerance: 1.05,
    concurrency: 8,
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

    if (arg === '--tolerance') {
      const value = argv[index + 1];

      if (value === undefined || value.startsWith('--')) {
        throw new Error('Missing value for --tolerance');
      }

      const tolerance = Number(value);

      if (!Number.isFinite(tolerance) || tolerance <= 0) {
        throw new Error('Invalid value for --tolerance');
      }

      config.tolerance = tolerance;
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
  }

  return config;
}
