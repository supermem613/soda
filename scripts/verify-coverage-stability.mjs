#!/usr/bin/env node
// Verify that contract coverage keys are REPRODUCIBLE across runs.
//
// The guard compares a committed ledger of keys against a fresh run, so a key
// that moves between two identical runs is not a redundancy signal, it is noise
// that would make the guard fire at random. This is the falsifiable test of that
// invariant: same tree, two runs, the key multiset must be identical.
//
//   node scripts/verify-coverage-stability.mjs
import { execFileSync } from "node:child_process";
import { readFileSync, writeFileSync, existsSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { isObjectOrNull, isRuntimeString } from "./runtime-type.mjs";

const repoRoot = fileURLToPath(new URL("..", import.meta.url));
const coveragePath = path.join(repoRoot, "test-results", "contract-coverage.json");
const snapshotPath = path.join(repoRoot, "test-results", "contract-coverage-previous.json");

const keysOf = (report) => {
  const counts = new Map();

  // The runner report carries every recorded call with its coverage key, so it
  // is the only source that yields the FULL multiset. The analyzer's report
  // keeps just the duplicated keys, which cannot show a key that appears once
  // and then moves.
  if (Array.isArray(report.files)) {
    for (const file of report.files) {
      for (const call of file?.gitCalls ?? []) {
        if (isRuntimeString(call?.key)) {
          counts.set(call.key, (counts.get(call.key) ?? 0) + 1);
        }
      }
    }
    return counts;
  }

  const entries = report.keyCounts ?? report.keys ?? report.allKeys ?? report.coverageKeys ?? report.calls;

  if (entries && !Array.isArray(entries) && isObjectOrNull(entries)) {
    for (const [key, count] of Object.entries(entries)) {
      if (Number.isFinite(count)) {
        counts.set(key, count);
      }
    }
    return counts;
  }

  for (const entry of entries ?? []) {
    const key = isRuntimeString(entry) ? entry : entry?.key;
    if (!isRuntimeString(key)) {
      continue;
    }
    if (entry && isObjectOrNull(entry) && Number.isFinite(entry.count)) {
      counts.set(key, entry.count);
    } else {
      counts.set(key, (counts.get(key) ?? 0) + 1);
    }
  }
  return counts;
};

// A runner report has no precomputed summary, so derive the same three numbers
// from the key multiset it does carry.
const summaryOf = (report, counts) => {
  if (report.summary) {
    return report.summary;
  }
  let totalCalls = 0;
  for (const count of counts.values()) {
    totalCalls += count;
  }
  return { totalCalls, uniqueKeys: counts.size, duplicateCalls: totalCalls - counts.size };
};

const compareReports = (previous, current) => {
  const a = keysOf(previous);
  const b = keysOf(current);
  const previousSummary = summaryOf(previous, a);
  const currentSummary = summaryOf(current, b);
  const drifted = [];
  const allKeys = new Set([...a.keys(), ...b.keys()]);

  for (const key of allKeys) {
    const from = a.get(key) ?? 0;
    const to = b.get(key) ?? 0;
    if (from !== to) {
      drifted.push({
        key,
        direction: from === 0 ? "appeared" : to === 0 ? "vanished" : "count-changed",
        from,
        to,
      });
    }
  }

  return {
    summaryDrift: {
      totalCalls: [previousSummary.totalCalls, currentSummary.totalCalls],
      uniqueKeys: [previousSummary.uniqueKeys, currentSummary.uniqueKeys],
      duplicateCalls: [previousSummary.duplicateCalls, currentSummary.duplicateCalls],
    },
    drifted,
  };
};

const printComparison = ({ summaryDrift, drifted }) => {
  console.log(JSON.stringify({ summaryDrift, driftedKeys: drifted.length, drifted }, null, 2));

  if (drifted.length > 0) {
    console.error(
      "\nUNSTABLE: coverage keys are not reproducible across identical runs. A ledger-based guard cannot be built on this key until the volatile input is redacted in normalizeArgv/normalizeOutput.",
    );
    return false;
  }
  console.log("\nSTABLE: identical key multiset across two runs.");
  return true;
};

const readCoverage = () => JSON.parse(readFileSync(coveragePath, "utf8"));

if (process.argv.includes("--gate")) {
  // Each run writes its own report so neither overwrites the other, and so the
  // analyzer's contract-coverage.json is left alone.
  const runLane = (outPath) => {
    execFileSync(process.execPath, ["test/run.mjs", "test/contracts/**/*.test.ts", "--report", outPath], {
      cwd: repoRoot,
      stdio: "inherit",
    });
    return JSON.parse(readFileSync(outPath, "utf8"));
  };

  const first = runLane(path.join(repoRoot, "test-results", "key-stability-first.json"));
  const second = runLane(path.join(repoRoot, "test-results", "key-stability-second.json"));
  process.exit(printComparison(compareReports(first, second)) ? 0 : 1);
}

const current = readCoverage();

if (!existsSync(snapshotPath)) {
  writeFileSync(snapshotPath, JSON.stringify(current, null, 2), "utf8");
  console.log("Snapshot taken. Re-run the contract lane and this script to compare.");
  process.exit(0);
}

const previous = JSON.parse(readFileSync(snapshotPath, "utf8"));
const comparison = compareReports(previous, current);
const summaryChanged = comparison.summaryDrift.uniqueKeys[0] !== comparison.summaryDrift.uniqueKeys[1];
printComparison(comparison);
if (summaryChanged || comparison.drifted.length > 0) {
  process.exit(1);
}
