import path from "node:path";

import { fs } from "./hostFs.js";

const DEFAULT_MAX_RENAME_ATTEMPTS = 3;
const MAX_RENAME_ATTEMPTS = 5;
const TRANSIENT_RENAME_CODES = new Set(["EACCES", "EBUSY", "EPERM"]);

export interface AtomicWriteOptions {
  maxRenameAttempts?: number;
}

export interface AtomicTempSweepOptions {
  graceMs: number;
  nowMs?: number;
  maxFiles?: number;
  maxBytes?: number;
}

export interface AtomicTempSweepResult {
  scanned: number;
  removed: number;
  removedBytes: number;
  capped: boolean;
}

export function atomicWriteFileSync(
  targetPath: string,
  data: string | NodeJS.ArrayBufferView,
  options: AtomicWriteOptions = {},
): void {
  const maxRenameAttempts = options.maxRenameAttempts ?? DEFAULT_MAX_RENAME_ATTEMPTS;
  if (!Number.isInteger(maxRenameAttempts) || maxRenameAttempts < 1 || maxRenameAttempts > MAX_RENAME_ATTEMPTS) {
    throw new Error(`maxRenameAttempts must be an integer from 1 to ${MAX_RENAME_ATTEMPTS}`);
  }

  fs.mkdirSync(path.dirname(targetPath), { recursive: true });
  const tempPath = `${targetPath}.tmp.${process.pid}.${Date.now()}`;
  try {
    fs.writeFileSync(tempPath, data, { flush: true });

    for (let attempt = 1; attempt <= maxRenameAttempts; attempt += 1) {
      try {
        fs.renameSync(tempPath, targetPath);
        return;
      } catch (error) {
        const code = (/* SAFETY: asserted as NodeJS.ErrnoException. */ error as NodeJS.ErrnoException).code;
        if (!code || !TRANSIENT_RENAME_CODES.has(code) || attempt === maxRenameAttempts) {
          throw error;
        }
      }
    }
  } finally {
    fs.rmSync(tempPath, { force: true });
  }
}

export function sweepStaleAtomicTemps(
  directory: string,
  basename: string,
  options: AtomicTempSweepOptions,
): AtomicTempSweepResult {
  const graceMs = finiteNonNegative(options.graceMs, "graceMs");
  const nowMs = finiteNonNegative(options.nowMs ?? Date.now(), "nowMs");
  const maxFiles = positiveInteger(options.maxFiles ?? 1_000, "maxFiles");
  const maxBytes = finiteNonNegative(options.maxBytes ?? 64 * 1024 * 1024, "maxBytes");
  const prefix = `${basename}.tmp.`;
  const result: AtomicTempSweepResult = { scanned: 0, removed: 0, removedBytes: 0, capped: false };

  if (!fs.existsSync(directory)) {
    return result;
  }

  for (const entry of fs.readdirSync(directory, { withFileTypes: true }).sort((a, b) => a.name.localeCompare(b.name))) {
    if (!entry.isFile() || !entry.name.startsWith(prefix)) {
      continue;
    }
    if (result.scanned === maxFiles) {
      result.capped = true;
      break;
    }
    result.scanned += 1;
    const filePath = path.join(directory, entry.name);
    const stat = fs.statSync(filePath);
    if (nowMs - stat.mtimeMs < graceMs) {
      continue;
    }
    if (result.removedBytes + stat.size > maxBytes) {
      result.capped = true;
      break;
    }
    fs.rmSync(filePath, { force: true });
    result.removed += 1;
    result.removedBytes += stat.size;
  }

  return result;
}

function positiveInteger(value: number, name: string): number {
  if (!Number.isInteger(value) || value <= 0) {
    throw new Error(`${name} must be a positive integer`);
  }
  return value;
}

function finiteNonNegative(value: number, name: string): number {
  if (!Number.isFinite(value) || value < 0) {
    throw new Error(`${name} must be a finite non-negative number`);
  }
  return value;
}
