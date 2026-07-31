#!/usr/bin/env node
// Derive the canonical fixture set EMPIRICALLY from what contracts actually
// build, instead of guessing which fixtures the lane needs.
//
//   node test-results/compiled/test/run.mjs --precompiled "test/contracts/**/*.test.ts"
//   node scripts/derive-contract-fixtures.mjs
//
// Method: every repo the lane touches is reduced to its ordered sequence of
// STATE-CONSTRUCTING calls. Repos sharing a prefix share a fixture, so the
// prefixes that recur across the most repos are the builders worth having. A
// prefix that appears in one repo only is that contract's own setup and is not a
// candidate.
import { readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const repoRoot = fileURLToPath(new URL("..", import.meta.url));
const reportPath = path.join(repoRoot, "test-results", "soda-tests.json");
const outPath = path.join(repoRoot, "test-results", "contract-fixtures.json");

// Verbs that CONSTRUCT state. Everything else observes it, and an observation is
// the contract itself rather than setup, so it can never belong to a builder.
const CONSTRUCTIVE = new Set([
  "init", "clone", "config", "add", "commit", "branch", "checkout", "remote",
  "update-ref", "update-index", "read-tree", "write-tree", "commit-tree",
  "symbolic-ref", "reset", "merge", "revert", "mktree", "tag", "worktree",
  "sparse-checkout", "fetch", "push", "hash-object",
]);

const report = JSON.parse(readFileSync(reportPath, "utf8"));

const repos = new Map();
for (const file of report.files ?? []) {
  const source = String(file.file).replace(/\\/g, "/").replace(/\.test\.js$/, ".test.ts");
  if (!source.startsWith("test/contracts/")) {
    continue;
  }
  for (const call of file.gitCalls ?? []) {
    const id = `${source}::${call.repo}`;
    let slot = repos.get(id);
    if (!slot) {
      slot = { file: source, calls: [], ms: 0 };
      repos.set(id, slot);
    }
    slot.calls.push(call);
    slot.ms += call.ms;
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

// The setup PREFIX is the run of constructive calls before the first
// observation. Constructive calls after that point are mid-test state changes,
// which are part of the scenario rather than fixture construction.
const sequences = [];
for (const [id, slot] of repos) {
  const prefix = [];
  let observations = 0;
  let setupMs = 0;
  for (const call of slot.calls) {
    if (observations === 0 && CONSTRUCTIVE.has(verbOf(call.argv))) {
      prefix.push(call.argv.join(" "));
      setupMs += call.ms;
    } else {
      observations += 1;
    }
  }
  if (prefix.length > 0) {
    sequences.push({ id, file: slot.file, prefix, setupCalls: prefix.length, setupMs, observations });
  }
}

// Cluster by every prefix length, so a shared 4-step base is found even when the
// repos diverge at step 5.
const clusters = new Map();
for (const seq of sequences) {
  for (let len = 1; len <= seq.prefix.length; len += 1) {
    const key = seq.prefix.slice(0, len).join(" | ");
    let slot = clusters.get(key);
    if (!slot) {
      slot = { steps: len, repos: new Set(), files: new Set(), ms: 0 };
      clusters.set(key, slot);
    }
    slot.repos.add(seq.id);
    slot.files.add(seq.file);
    slot.ms += seq.setupMs;
  }
}

// Value of turning a prefix into a builder: every repo after the first stops
// paying for those steps, because a built fixture is handed on by filesystem
// copy at zero git spawns.
const candidates = [...clusters.entries()]
  .map(([prefix, slot]) => ({
    prefix,
    steps: slot.steps,
    repos: slot.repos.size,
    files: slot.files.size,
    savedCalls: slot.steps * (slot.repos.size - 1),
  }))
  .filter((c) => c.repos > 1 && c.savedCalls > 0)
  .sort((a, b) => b.savedCalls - a.savedCalls);

// A longer prefix subsumes a shorter one it starts with, so keep only maximal
// candidates: reporting both would double-count the same saving.
const chosen = [];
for (const candidate of candidates) {
  const subsumed = chosen.some(
    (kept) => kept.prefix.startsWith(candidate.prefix) && kept.repos >= candidate.repos,
  );
  if (!subsumed) {
    chosen.push(candidate);
  }
}

const totalSetup = sequences.reduce((sum, s) => sum + s.setupCalls, 0);

// The exact minimum for setup, not an estimate.
//
// Treat every setup prefix as a path in a trie. Materializing the whole trie
// costs one git call per DISTINCT node, because each node is built once from its
// parent and then handed to every repo beneath it by filesystem copy, which
// spawns no git. So the trie node count is the floor for fixture construction,
// against which today's cost is the sum of every repo's full prefix, paid again
// from scratch by each repo.
const trieNodes = clusters.size;

/**
 * The floor once gratuitous naming differences are removed.
 *
 * The candidate list shows one fixture written several ways: `add a.txt`,
 * `add f.txt`, `add conf.txt` and `add README.md`, each followed by `commit -qm`
 * with a different message. None of those differences is part of any contract,
 * yet each one forks the trie and forces another real repo to be built. Counting
 * nodes again with file names and commit messages canonicalized separates cost
 * that buys coverage from cost that buys nothing.
 */
function canonicalizeStep(step) {
  const parts = step.split(" ");
  const out = [];
  for (let i = 0; i < parts.length; i += 1) {
    const part = parts[i];
    if (part === "-m" || part === "-qm" || part === "--message") {
      out.push(part, "<msg>");
      break;
    }
    out.push(/[./\\]/.test(part) && !part.startsWith("-") ? "<file>" : part);
  }
  return out.join(" ");
}

const canonicalNodes = new Set();
for (const seq of sequences) {
  const canonical = seq.prefix.map(canonicalizeStep);
  for (let len = 1; len <= canonical.length; len += 1) {
    canonicalNodes.add(canonical.slice(0, len).join(" | "));
  }
}

/**
 * Estimate the observation floor the same way, which is the number that cannot
 * be derived exactly until states are canonical.
 *
 * An observation's input is its fixture PLUS how far that repo has since
 * evolved, so the key is the canonical setup prefix, the number of state
 * changes that preceded the call, and the normalized command. Two contracts that
 * ask the same question of the same fixture at the same point in its life are
 * the same contract, however differently their files are written today.
 */
const observationKeys = new Set();
let observationCalls = 0;
for (const [, slot] of repos) {
  const prefix = [];
  let mutations = 0;
  let started = false;
  for (const call of slot.calls) {
    const constructive = CONSTRUCTIVE.has(verbOf(call.argv));
    if (!started && constructive) {
      prefix.push(canonicalizeStep(call.argv.join(" ")));
      continue;
    }
    started = true;
    if (constructive) {
      mutations += 1;
      continue;
    }
    observationCalls += 1;
    observationKeys.add(`${prefix.join(" | ")}@${mutations}::${canonicalizeStep(call.argv.join(" "))}`);
  }
}

const summary = {
  reposBuilt: sequences.length,
  totalSetupCalls: totalSetup,
  totalObservationCalls: observationCalls,
  minimumSetupCalls: trieNodes,
  setupCallsRemovable: totalSetup - trieNodes,
  minimumSetupCallsCanonicalized: canonicalNodes.size,
  setupCallsRemovableCanonicalized: totalSetup - canonicalNodes.size,
  minimumObservationCalls: observationKeys.size,
  observationCallsRemovable: observationCalls - observationKeys.size,
  projectedLaneFloor: canonicalNodes.size + observationKeys.size,
  builderCandidates: chosen.length,
};

writeFileSync(outPath, `${JSON.stringify({ summary, candidates: chosen.slice(0, 40), sequences }, null, 2)}\n`, "utf8");

console.log(JSON.stringify(summary, null, 2));
console.log("\nTop fixture candidates (prefix shared by N repos):");
for (const c of chosen.slice(0, 15)) {
  console.log(`  saves ${String(c.savedCalls).padStart(3)}  ${c.repos} repos / ${c.files} files  [${c.steps} steps]  ${c.prefix.slice(0, 100)}`);
}
console.log(`\nFull report: test-results/contract-fixtures.json`);
