#!/usr/bin/env node
// Verify that contract coverage keys are REPRODUCIBLE across runs.
//
// The guard compares a committed ledger of keys against a fresh run, so a key
// that moves between two identical runs is not a redundancy signal, it is noise
// that would make the guard fire at random. This is the falsifiable test of that
// invariant: same tree, two runs, the key multiset must be identical.
//
//   node scripts/verify-coverage-stability.mjs
import { readFileSync, writeFileSync, existsSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const repoRoot = fileURLToPath(new URL("..", import.meta.url));
const coveragePath = path.join(repoRoot, "test-results", "contract-coverage.json");
const snapshotPath = path.join(repoRoot, "test-results", "contract-coverage-previous.json");

const current = JSON.parse(readFileSync(coveragePath, "utf8"));

if (!existsSync(snapshotPath)) {
  writeFileSync(snapshotPath, JSON.stringify(current, null, 2), "utf8");
  console.log("Snapshot taken. Re-run the contract lane and this script to compare.");
  process.exit(0);
}

const previous = JSON.parse(readFileSync(snapshotPath, "utf8"));

const keysOf = (report) => {
  const counts = new Map();
  for (const dup of report.duplicateKeys ?? []) {
    counts.set(dup.key, dup.count);
  }
  return counts;
};

const a = keysOf(previous);
const b = keysOf(current);

const drifted = [];
for (const [key, count] of b) {
  if (!a.has(key)) {
    drifted.push({ key, direction: "appeared", count });
  } else if (a.get(key) !== count) {
    drifted.push({ key, direction: "count-changed", from: a.get(key), to: count });
  }
}
for (const [key, count] of a) {
  if (!b.has(key)) {
    drifted.push({ key, direction: "vanished", count });
  }
}

const summaryDrift = {
  totalCalls: [previous.summary.totalCalls, current.summary.totalCalls],
  uniqueKeys: [previous.summary.uniqueKeys, current.summary.uniqueKeys],
  duplicateCalls: [previous.summary.duplicateCalls, current.summary.duplicateCalls],
};

console.log(JSON.stringify({ summaryDrift, driftedKeys: drifted.length, drifted: drifted.slice(0, 20) }, null, 2));

if (previous.summary.uniqueKeys !== current.summary.uniqueKeys || drifted.length > 0) {
  console.error(
    "\nUNSTABLE: coverage keys are not reproducible across identical runs. A ledger-based guard cannot be built on this key until the volatile input is redacted in normalizeArgv/normalizeOutput.",
  );
  process.exit(1);
}
console.log("\nSTABLE: identical key multiset across two runs.");
