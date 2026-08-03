#!/usr/bin/env node
// Report what the contract lane's git calls actually cover, from the last runner
// report, so the redundancy guard's target is a measured number rather than an
// opinion.
//
//   node test-results/compiled/test/run.mjs --precompiled "test/contracts/**/*.test.ts"
//   node scripts/analyze-contract-coverage.mjs
//
// A DUPLICATE here means two calls agreed on all three parts of the triple: the
// same repo state, the same normalized command, and the same observed output.
// That is the definition of a contract that proves nothing the other did not.
import { readFileSync, writeFileSync, mkdirSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const repoRoot = fileURLToPath(new URL("..", import.meta.url));
const reportPath = path.join(repoRoot, "test-results", "soda-tests.json");
const outPath = path.join(repoRoot, "test-results", "contract-coverage.json");

const report = JSON.parse(readFileSync(reportPath, "utf8"));

const calls = [];
let countedSpawns = 0;
for (const file of report.files ?? []) {
  const source = String(file.file).replace(/\\/g, "/").replace(/\.test\.js$/, ".test.ts");
  if (!source.startsWith("test/contracts/")) {
    continue;
  }
  countedSpawns += Number(file.gitSpawns ?? 0);
  for (const call of file.gitCalls ?? []) {
    calls.push({ ...call, file: source });
  }
}

if (calls.length === 0) {
  console.error("No contract git calls in the report. Run the contract lane first; see the header of this script.");
  process.exit(1);
}

const byKey = new Map();
const byArgv = new Map();
const byVerb = new Map();
const byFile = new Map();
for (const call of calls) {
  const argv = call.argv.join(" ");
  push(byKey, call.key, call);
  push(byArgv, argv, call);
  push(byVerb, verbOf(call.argv), call);
  push(byFile, call.file, call);
}

function push(map, key, value) {
  const slot = map.get(key);
  if (slot) {
    slot.push(value);
  } else {
    map.set(key, [value]);
  }
}

function verbOf(argv) {
  for (let i = 0; i < argv.length; i += 1) {
    if (argv[i] === "-c") {
      i += 1;
      continue;
    }
    if (!argv[i].startsWith("-")) {
      return argv[i];
    }
  }
  return "unknown";
}

const CONSTRUCTIVE_VERBS = new Set([
  "init", "clone", "config", "add", "commit", "branch", "checkout", "remote",
  "update-ref", "update-index", "read-tree", "write-tree", "commit-tree",
  "symbolic-ref", "reset", "merge", "revert", "mktree", "tag", "worktree",
  "sparse-checkout", "fetch", "push", "hash-object",
]);

const duplicateKeys = [...byKey.entries()]
  .filter(([, group]) => group.length > 1)
  .map(([key, group]) => ({
    key,
    argv: group[0].argv.join(" "),
    count: group.length,
    wastedCalls: group.length - 1,
    ms: Math.round(group.reduce((sum, c) => sum + c.ms, 0)),
    files: [...new Set(group.map((c) => c.file))],
    crossFile: new Set(group.map((c) => c.file)).size > 1,
  }))
  .sort((a, b) => b.wastedCalls - a.wastedCalls);

const repeatedArgv = [...byArgv.entries()]
  .filter(([, group]) => group.length > 1)
  .map(([argv, group]) => ({
    argv,
    count: group.length,
    distinctStates: new Set(group.map((c) => c.stateId)).size,
    distinctOutputs: new Set(group.map((c) => c.outputId)).size,
    ms: Math.round(group.reduce((sum, c) => sum + c.ms, 0)),
    files: [...new Set(group.map((c) => c.file))].length,
  }))
  .sort((a, b) => b.count - a.count);

const verbs = [...byVerb.entries()]
  .map(([verb, group]) => ({
    verb,
    calls: group.length,
    ms: Math.round(group.reduce((sum, c) => sum + c.ms, 0)),
    unique: new Set(group.map((c) => c.key)).size,
  }))
  .sort((a, b) => b.calls - a.calls);

const inBuilder = calls.filter((c) => c.builder !== null).length;
const wasted = duplicateKeys.reduce((sum, d) => sum + d.wastedCalls, 0);
const wastedMs = duplicateKeys.reduce((sum, d) => sum + Math.round((d.ms / d.count) * d.wastedCalls), 0);
const fileBreakdown = [...byFile.entries()]
  .sort(([a], [b]) => a.localeCompare(b))
  .map(([file, group]) => {
    const inSanctionedBuilder = group.filter((call) => call.builder !== null).length;
    const setupCalls = group.filter((call) => CONSTRUCTIVE_VERBS.has(verbOf(call.argv)));
    const observationCalls = group.length - setupCalls.length;

    return {
      file,
      totalCalls: group.length,
      inSanctionedBuilder,
      outsideBuilder: group.length - inSanctionedBuilder,
      setupCalls: setupCalls.length,
      observationCalls,
      unattributedSetupCalls: setupCalls.filter((call) => call.builder === null).length,
    };
  });

const summary = {
  measuredOn: new Date().toISOString().slice(0, 10),
  totalCalls: calls.length,
  countedSpawns,
  // A call the recorder cannot see is a call the guard cannot gate, so the gap
  // is reported rather than left to be discovered as a hole later.
  unrecordedSpawns: countedSpawns - calls.length,
  uniqueKeys: byKey.size,
  duplicateCalls: wasted,
  duplicateMs: wastedMs,
  distinctCommands: byArgv.size,
  inSanctionedBuilder: inBuilder,
  outsideBuilder: calls.length - inBuilder,
  files: new Set(calls.map((c) => c.file)).size,
};

mkdirSync(path.dirname(outPath), { recursive: true });
writeFileSync(
  outPath,
  `${JSON.stringify({ summary, files: fileBreakdown, verbs, duplicateKeys, repeatedArgv: repeatedArgv.slice(0, 60) }, null, 2)}\n`,
  "utf8",
);

console.log(JSON.stringify(summary, null, 2));
console.log(`\nTop duplicate triples (same state, same command, same output):`);
for (const dup of duplicateKeys.slice(0, 25)) {
  console.log(
    `  ${String(dup.wastedCalls).padStart(3)} wasted  ${dup.crossFile ? "cross-file" : "same-file "}  ${dup.argv.slice(0, 80)}`,
  );
}
console.log(`\nFull report: test-results/contract-coverage.json`);
