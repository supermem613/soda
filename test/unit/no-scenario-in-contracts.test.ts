import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { readdirSync, readFileSync, existsSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const contractsDir = fileURLToPath(new URL("../contracts", import.meta.url));
const repoRoot = fileURLToPath(new URL("../..", import.meta.url));

// test/run.mjs routes test/contracts/* to the production PAL, so every file
// here spawns real git. A real spawn costs ~90ms of Windows process creation, so
// a contract that re-enacts an sd lifecycle pays that tax dozens of times to
// prove behaviour that has nothing to do with the git boundary.
//
// The rule these guards enforce: a contract asserts what REAL GIT does, and
// nothing else. If an assertion stays true when git's clean/smudge/eol/attribute
// filters are the identity, it is a scenario and belongs in a MemoryPal
// component test. Filter-coupled work is split, never kept whole: a minimal card
// proves the git boundary, and the lifecycle around it moves to MemoryPal.
//
// A contract may still drive sd a little, because some boundaries are only
// observable through soda (a smudge filter applied on checkout, a real detached
// child process). That is why the budget is a small number rather than zero.
const MAX_RUNSD_CALLS = 2;

interface Waiver {
  count: number;
  reason: string;
}

// A DECISION: this file exceeds the budget on purpose because the extra sd calls
// are the only way to observe a real-git behaviour MemoryPal cannot model.
// Entries here are permanent and must say which git behaviour justifies them.
const INTENTIONAL_BOUNDARY: Record<string, Waiver> = {};

// DEBT: scenario execution that has not been migrated yet. This is the burndown
// ledger for the contract restructuring. Its terminal state is empty; nothing
// should ever be added here without a migration plan. Kept separate from
// INTENTIONAL_BOUNDARY so debt can never be mistaken for a decision.
const KNOWN_DEFERRED: Record<string, Waiver> = {
  "test/contracts/materialize/head-worktree-form.test.ts": {
    count: 10,
    reason: "chunk-anchoring lifecycle (change/assign/diff/chunks/chunk/submit/revert); split the autocrlf boundary into a card and move the lifecycle to MemoryPal",
  },
  "test/contracts/revert/apply-revert-haverev.test.ts": {
    count: 10,
    reason: "pack/apply/revert lifecycle with no filter coupling; moves to MemoryPal wholesale",
  },
  "test/contracts/materialize/pack-facet-form.test.ts": {
    count: 8,
    reason: "pack facet round-trip lifecycle; split the blob-form boundary from the chunk scenario",
  },
  "test/contracts/reconcile/carry-worktree-form.test.ts": {
    count: 8,
    reason: "stream/submit/pull carry lifecycle; split the eol carry boundary from the reconcile scenario",
  },
  "test/contracts/diff/batched-attribution.test.ts": {
    count: 7,
    reason: "diff attribution lifecycle with no filter coupling; moves to MemoryPal wholesale",
  },
  "test/contracts/materialize/shelf-restore-eol.test.ts": {
    count: 7,
    reason: "shelf save/restore lifecycle; split the eol restore boundary from the shelf scenario",
  },
  "test/contracts/revert/haverev-recorded-forms.test.ts": {
    count: 5,
    reason: "have-revision recording lifecycle with no filter coupling; moves to MemoryPal wholesale",
  },
  "test/contracts/materialize/materialize-eol.test.ts": {
    count: 4,
    reason: "merge --abort worktree-form scenario; split the eol boundary card from the merge scenario",
  },
  "test/contracts/revert/large-blob-restore-contract.test.ts": {
    count: 4,
    reason: "large-blob restore lifecycle; the boundary is the sync buffer cap, the rest is scenario",
  },
  "test/contracts/vdiff/vdiff-nonblocking-subprocess.test.ts": {
    count: 4,
    reason: "spawns a real detached child; likely reclassifies to INTENTIONAL_BOUNDARY once trimmed",
  },
  "test/contracts/diff/gitattributes-drivers.test.ts": {
    count: 3,
    reason: "gitattributes diff drivers; split the attribute boundary card from the diff scenario",
  },
  "test/contracts/reconcile/phantom-dirty-fast-forward.test.ts": {
    count: 3,
    reason: "push/status/pull phantom scenario; split the autocrlf phantom boundary from the pull scenario",
  },
  "test/contracts/revert/case-collision.test.ts": {
    count: 3,
    reason: "case-collision revert scenario; the boundary is the filesystem case property, the rest is scenario",
  },
  // Arrived from main after this ledger was seeded, and caught by this guard on
  // the next refresh. Real hook bodies are executed, so a residue of these must
  // stay on real git: a hook process cannot run under MemoryPal. The bulk is
  // soda policy though (flag and config skips, non-moving switches, nonzero exit
  // treated as a warning), which is observable from the envelope and journal and
  // belongs in MemoryPal.
  "test/contracts/git/lifecycle-hook-checkout-boundary.test.ts": {
    count: 14,
    reason: "70.2s/6 tests; keep 'runs once after a moving stream switch' and the git argument contract as cards, move the --no-hooks, config-disabled and non-moving-switch policy to MemoryPal",
  },
  "test/contracts/reconcile/lifecycle-hook-boundary.test.ts": {
    count: 9,
    reason: "54.7s/6 tests; keep 'runs once after a fast-forward pull' as a card, move the --no-hooks, preview, nonzero-exit-warning and JSON-envelope policy to MemoryPal",
  },
  "test/contracts/reconcile/lifecycle-hook-config-journal.test.ts": {
    count: 7,
    reason: "27.9s/3 tests; 'reports lifecycleHooks.enabled through sd config list' spends 2.9s of real git on a config read and is pure MemoryPal work",
  },
};

// Matches both runSd and its working-directory variant runSdIn.
const RUNSD_CALL = /\brunSd(?:In)?\s*\(/g;

function walkContractFiles(dir: string): string[] {
  const out: string[] = [];
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      out.push(...walkContractFiles(full));
    } else if (entry.isFile() && entry.name.endsWith(".test.ts")) {
      out.push(full);
    }
  }
  return out;
}

function relPath(file: string): string {
  return path.relative(repoRoot, file).split(path.sep).join("/");
}

function countRunSd(file: string): number {
  return (readFileSync(file, "utf8").match(RUNSD_CALL) ?? []).length;
}

function waiverFor(rel: string): { bucket: string; waiver: Waiver } | null {
  if (rel in INTENTIONAL_BOUNDARY) {
    return { bucket: "INTENTIONAL_BOUNDARY", waiver: INTENTIONAL_BOUNDARY[rel] };
  }
  if (rel in KNOWN_DEFERRED) {
    return { bucket: "KNOWN_DEFERRED", waiver: KNOWN_DEFERRED[rel] };
  }
  return null;
}

describe("contracts stay git-boundary shaped", () => {
  it("no contract drives an sd lifecycle unless it is waived", () => {
    const offenders: string[] = [];
    for (const file of walkContractFiles(contractsDir)) {
      const rel = relPath(file);
      const count = countRunSd(file);
      if (count <= MAX_RUNSD_CALLS || waiverFor(rel) !== null) {
        continue;
      }
      offenders.push(
        `${rel} makes ${count} runSd calls (budget ${MAX_RUNSD_CALLS}).\n` +
          `    A contract verifies what real git does, not what an sd lifecycle does.\n` +
          `    Move the scenario to a MemoryPal component test under test/component/ and keep only\n` +
          `    the git-boundary assertion here. If those calls genuinely observe a real-git behaviour\n` +
          `    MemoryPal cannot model, add an INTENTIONAL_BOUNDARY entry naming that behaviour.`,
      );
    }
    assert.deepEqual(offenders, [], `scenario execution leaked into contracts:\n  ${offenders.join("\n  ")}`);
  });

  it("every waiver still points at a contract that exists", () => {
    const stale: string[] = [];
    for (const [bucket, entries] of [
      ["INTENTIONAL_BOUNDARY", INTENTIONAL_BOUNDARY],
      ["KNOWN_DEFERRED", KNOWN_DEFERRED],
    ] as Array<[string, Record<string, Waiver>]>) {
      for (const rel of Object.keys(entries)) {
        if (!existsSync(path.join(repoRoot, rel))) {
          stale.push(`${bucket} lists ${rel}, which no longer exists; remove the entry.`);
        }
      }
    }
    assert.deepEqual(stale, [], `stale waivers:\n  ${stale.join("\n  ")}`);
  });

  it("every waiver records the current call count, so the ledger cannot silently rot", () => {
    const drifted: string[] = [];
    for (const [bucket, entries] of [
      ["INTENTIONAL_BOUNDARY", INTENTIONAL_BOUNDARY],
      ["KNOWN_DEFERRED", KNOWN_DEFERRED],
    ] as Array<[string, Record<string, Waiver>]>) {
      for (const [rel, waiver] of Object.entries(entries)) {
        const full = path.join(repoRoot, rel);
        if (!existsSync(full)) {
          continue;
        }
        const actual = countRunSd(full);
        if (actual === waiver.count) {
          continue;
        }
        drifted.push(
          actual > waiver.count
            ? `${bucket} ${rel}: runSd calls grew ${waiver.count} -> ${actual}. A waived contract must not take on more scenario work.`
            : `${bucket} ${rel}: runSd calls shrank ${waiver.count} -> ${actual}. Lower the recorded count, and drop the entry entirely once it is at or under ${MAX_RUNSD_CALLS}.`,
        );
      }
    }
    assert.deepEqual(drifted, [], `waiver counts no longer match the source:\n  ${drifted.join("\n  ")}`);
  });

  it("records how much scenario debt is left to migrate", () => {
    // Not a threshold: this pins the burndown so a reader sees the ledger shrink
    // and so re-adding a migrated file fails loudly. Terminal state is 0.
    const remaining = Object.keys(KNOWN_DEFERRED).length;
    assert.equal(
      remaining,
      16,
      `KNOWN_DEFERRED holds ${remaining} contracts. Update this count as the migration burns down; the target is 0.`,
    );
  });
});
