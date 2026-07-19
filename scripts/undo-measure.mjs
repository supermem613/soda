import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const DEFAULTS = {
  maxFiles: 10_000,
  maxBytes: 1024 * 1024 * 1024,
  maxMs: 1_000,
  maxRssMb: 512,
};

export function measureUndoTree(root, limits = {}) {
  const resolvedRoot = path.resolve(root);
  const maxFiles = positiveInteger(limits.maxFiles, DEFAULTS.maxFiles, "maxFiles");
  const maxBytes = positiveInteger(limits.maxBytes, DEFAULTS.maxBytes, "maxBytes");
  const maxMs = positiveInteger(limits.maxMs, DEFAULTS.maxMs, "maxMs");
  const maxRssMb = positiveInteger(limits.maxRssMb, DEFAULTS.maxRssMb, "maxRssMb");
  const maxRssBytes = maxRssMb * 1024 * 1024;
  const startedAt = Date.now();
  const deadline = startedAt + maxMs;
  const stack = [resolvedRoot];
  let files = 0;
  let bytes = 0;
  let truncated = false;
  let reason = null;

  if (!fs.statSync(resolvedRoot).isDirectory()) {
    throw new Error(`undo measurement root is not a directory: ${resolvedRoot}`);
  }

  while (stack.length > 0 && !truncated) {
    if (Date.now() > deadline) {
      truncated = true;
      reason = "maxMs";
      break;
    }
    if (process.memoryUsage().rss > maxRssBytes) {
      truncated = true;
      reason = "maxRssMb";
      break;
    }
    const current = stack.pop();
    for (const entry of fs.readdirSync(current, { withFileTypes: true })) {
      if (Date.now() > deadline) {
        truncated = true;
        reason = "maxMs";
        break;
      }
      const absolute = path.join(current, entry.name);
      if (entry.isDirectory()) {
        stack.push(absolute);
        continue;
      }
      if (!entry.isFile()) {
        continue;
      }
      if (files === maxFiles) {
        truncated = true;
        reason = "maxFiles";
        break;
      }
      const size = fs.statSync(absolute).size;
      if (bytes + size > maxBytes) {
        truncated = true;
        reason = "maxBytes";
        break;
      }
      files += 1;
      bytes += size;
    }
  }

  return {
    root: resolvedRoot,
    files,
    bytes,
    elapsedMs: Date.now() - startedAt,
    rssBytes: process.memoryUsage().rss,
    truncated,
    reason,
    limits: { maxFiles, maxBytes, maxMs, maxRssMb },
  };
}

export function parseUndoMeasureArgs(argv) {
  const limits = {};
  let root;
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index];
    if (!arg.startsWith("--")) {
      if (root !== undefined) {
        throw new Error("undo measurement accepts exactly one root path");
      }
      root = arg;
      continue;
    }
    const value = argv[index + 1];
    if (value === undefined) {
      throw new Error(`missing value for ${arg}`);
    }
    index += 1;
    switch (arg) {
      case "--max-files":
        limits.maxFiles = positiveInteger(value, undefined, "max-files");
        break;
      case "--max-bytes":
        limits.maxBytes = positiveInteger(value, undefined, "max-bytes");
        break;
      case "--max-ms":
        limits.maxMs = positiveInteger(value, undefined, "max-ms");
        break;
      case "--max-rss-mb":
        limits.maxRssMb = positiveInteger(value, undefined, "max-rss-mb");
        break;
      default:
        throw new Error(`unknown option ${arg}`);
    }
  }
  if (root === undefined) {
    throw new Error("undo measurement requires a root path");
  }
  return { root, limits };
}

function positiveInteger(value, fallback, label) {
  if (value === undefined) {
    return fallback;
  }
  const parsed = Number(value);
  if (!Number.isSafeInteger(parsed) || parsed <= 0) {
    throw new Error(`${label} must be a positive integer`);
  }
  return parsed;
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try {
    const { root, limits } = parseUndoMeasureArgs(process.argv.slice(2));
    process.stdout.write(`${JSON.stringify(measureUndoTree(root, limits))}\n`);
  } catch (error) {
    process.stderr.write(`${error instanceof Error ? error.message : String(error)}\n`);
    process.exitCode = 1;
  }
}
