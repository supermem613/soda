#!/usr/bin/env node
/**
 * Measures shared review file-index / file-nav cost at large review sizes.
 * Gate tree/Live work on these numbers, not on anecdote.
 *
 * Usage:
 *   node --import tsx scripts/bench-review-file-nav.ts --json
 *   node --import tsx scripts/bench-review-file-nav.ts --json --sizes 200,500,1000,2000 --baseline-out path.json
 */
import { mkdirSync, writeFileSync } from "node:fs";
import path from "node:path";
import { performance } from "node:perf_hooks";
import { fileURLToPath } from "node:url";
import { buildReviewFileIndex } from "../src/review/fileIndex.js";
import {
  filterReviewFileIndex,
  stepReviewFileSelection,
} from "../src/review/fileNav.js";
import type { VdiffRecord } from "../src/review/records.js";

const DEFAULT_SIZES = [200, 500, 1000, 2000];
const ITERATIONS = 25;
const WARMUP = 5;

export interface SizeMeasurement {
  files: number;
  buildIndexMs: number;
  filterEmptyMs: number;
  filterHitMs: number;
  filterMissMs: number;
  stepWrapMs: number;
}

export interface BenchReport {
  measuredAt: string;
  iterations: number;
  warmup: number;
  host: {
    platform: string;
    arch: string;
    node: string;
  };
  sizes: SizeMeasurement[];
}

type ParseArgsResultContract = {
  json: boolean;
  sizes: number[];
  baselineOut: string | null;
};
function parseArgs(argv: string[]): ParseArgsResultContract {
  let json = false;
  let sizes = DEFAULT_SIZES.slice();
  let baselineOut: string | null = null;
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === "--json") {
      json = true;
    } else if (arg === "--sizes") {
      const raw = argv[i + 1];
      if (!raw) {
        throw new Error("Missing value for --sizes");
      }
      sizes = raw.split(",").map((part) => {
        const n = Number.parseInt(part.trim(), 10);
        if (!Number.isInteger(n) || n < 1) {
          throw new Error(`Invalid size: ${part}`);
        }
        return n;
      });
      i += 1;
    } else if (arg === "--baseline-out") {
      baselineOut = argv[i + 1] ?? null;
      if (!baselineOut) {
        throw new Error("Missing value for --baseline-out");
      }
      i += 1;
    } else if (arg === "--help" || arg === "-h") {
      console.log(
        "Usage: node --import tsx scripts/bench-review-file-nav.ts [--json] [--sizes 200,500,1000,2000] [--baseline-out path]",
      );
      process.exit(0);
    } else {
      throw new Error(`Unknown argument: ${arg}`);
    }
  }
  return { json, sizes, baselineOut };
}

export function makeSyntheticFileBundle(count: number): VdiffRecord[] {
  const records: VdiffRecord[] = [];
  for (let i = 0; i < count; i += 1) {
    const dir = `pkg${String(i % 40).padStart(2, "0")}/mod${String(i % 25).padStart(2, "0")}`;
    const name = `file-${String(i).padStart(5, "0")}.ts`;
    records.push(/* SAFETY: asserted as VdiffRecord. */ {
      kind: "file",
      path: `${dir}/${name}`,
      cl: i % 7 === 0 ? "feature" : "default",
      action: i % 11 === 0 ? "add" : "edit",
      additions: (i % 17) + 1,
      deletions: i % 5,
    } as VdiffRecord);
  }
  return records;
}

function median(samples: number[]): number {
  if (samples.length === 0) {
    throw new Error("median requires samples");
  }
  const sorted = [...samples].sort((a, b) => a - b);
  const mid = Math.floor(sorted.length / 2);
  if (sorted.length % 2 === 0) {
    return (sorted[mid - 1]! + sorted[mid]!) / 2;
  }
  return sorted[mid]!;
}

function timeMedian(fn: () => void, iterations: number, warmup: number): number {
  for (let i = 0; i < warmup; i += 1) {
    fn();
  }
  const samples: number[] = [];
  for (let i = 0; i < iterations; i += 1) {
    const start = performance.now();
    fn();
    samples.push(performance.now() - start);
  }
  return Number(median(samples).toFixed(4));
}

export function measureReviewFileNavAtSize(
  files: number,
  iterations = ITERATIONS,
  warmup = WARMUP,
): SizeMeasurement {
  const bundle = makeSyntheticFileBundle(files);
  let index = buildReviewFileIndex(bundle);

  const buildIndexMs = timeMedian(() => {
    index = buildReviewFileIndex(bundle);
  }, iterations, warmup);

  const filterEmptyMs = timeMedian(() => {
    filterReviewFileIndex(index, "");
  }, iterations, warmup);

  const filterHitMs = timeMedian(() => {
    filterReviewFileIndex(index, "pkg01/mod");
  }, iterations, warmup);

  const filterMissMs = timeMedian(() => {
    filterReviewFileIndex(index, "zz-no-such-path-token");
  }, iterations, warmup);

  const total = index.total;
  let cursor = 0;
  const stepWrapMs = timeMedian(() => {
    for (let i = 0; i < total; i += 1) {
      cursor = stepReviewFileSelection(cursor, total, 1);
    }
  }, iterations, warmup);

  return {
    files,
    buildIndexMs,
    filterEmptyMs,
    filterHitMs,
    filterMissMs,
    stepWrapMs,
  };
}

export function runReviewFileNavBench(sizes: number[] = DEFAULT_SIZES): BenchReport {
  const sorted = [...new Set(sizes)].sort((a, b) => a - b);
  const report: BenchReport = {
    measuredAt: new Date().toISOString(),
    iterations: ITERATIONS,
    warmup: WARMUP,
    host: {
      platform: process.platform,
      arch: process.arch,
      node: process.version,
    },
    sizes: sorted.map((files) => measureReviewFileNavAtSize(files)),
  };
  return report;
}

function main(): void {
  const options = parseArgs(process.argv.slice(2));
  const report = runReviewFileNavBench(options.sizes);
  if (options.baselineOut) {
    const resolved = path.resolve(options.baselineOut);
    mkdirSync(path.dirname(resolved), { recursive: true });
    writeFileSync(resolved, `${JSON.stringify(report, null, 2)}\n`, "utf8");
  }
  if (options.json) {
    process.stdout.write(`${JSON.stringify(report, null, 2)}\n`);
    return;
  }
  for (const row of report.sizes) {
    console.log(
      [
        `files=${row.files}`,
        `build=${row.buildIndexMs}ms`,
        `filterEmpty=${row.filterEmptyMs}ms`,
        `filterHit=${row.filterHitMs}ms`,
        `filterMiss=${row.filterMissMs}ms`,
        `stepWrap=${row.stepWrapMs}ms`,
      ].join(" "),
    );
  }
}

const isMain =
  Boolean(process.argv[1]) &&
  path.resolve(process.argv[1]!) === path.resolve(fileURLToPath(import.meta.url));
if (isMain) {
  try {
    main();
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    console.error(message);
    process.exit(1);
  }
}
