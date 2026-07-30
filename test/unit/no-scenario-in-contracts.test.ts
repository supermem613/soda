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

// The number of contracts still carrying scenario debt. Checked directionally
// so that paying debt down and taking debt on give different instructions.
const EXPECTED_DEFERRED = 16;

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
    count: 5,
    reason: "11.5s/2 tests -> 5.4s/1; the edit and the delete now travel in one pack, so apply re-applies both and revert undoes both over one repository. Stays on real git: it guards a have-revision resolving to a commit instead of a blob, which is real-git object-model behaviour",
  },
  "test/contracts/materialize/pack-facet-form.test.ts": {
    count: 8,
    reason: "15.2s/2 tests -> 6.8s/1; the chunk-scoped and whole-file round trips now share one author and one recipient instead of building four autocrlf repos. Filter-coupled, so the remaining lifecycle needs the MemoryPal filter shim before it can move",
  },
  "test/contracts/reconcile/carry-worktree-form.test.ts": {
    count: 8,
    reason: "stream/submit/pull carry lifecycle; split the eol carry boundary from the reconcile scenario",
  },
  "test/contracts/diff/batched-attribution.test.ts": {
    count: 3,
    reason: "14.3s/3 tests -> 4.9s/1; nested paths, the wide changelist and the oversized file now go through ONE batch, which tests attribution harder rather than less. Stays on real git: the subject is soda splitting real batched diff output, which MemoryPal cannot stand in for",
  },
  "test/contracts/materialize/shelf-restore-eol.test.ts": {
    count: 7,
    reason: "shelf save/restore lifecycle; split the eol restore boundary from the shelf scenario",
  },
  "test/contracts/revert/haverev-recorded-forms.test.ts": {
    count: 4,
    reason: "10.7s/2 tests -> 5.1s/1; the assign-side and pack-side form checks share one repository, and the assign side now covers an edit, an add and a delete rather than a single edit",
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
    reason: "12.4s/3 tests -> 5.4s/1; the three attempts now share one collision fixture, ordered non-mutating first. Still over budget: the boundary is the case-insensitive filesystem, but resolving it drives sd revert",
  },
  // Arrived from main after this ledger was seeded, and caught by this guard on
  // the next refresh. Real hook bodies are executed, so a residue of these must
  // stay on real git: a hook process cannot run under MemoryPal. The bulk is
  // soda policy though (flag and config skips, non-moving switches, nonzero exit
  // treated as a warning), which is observable from the envelope and journal and
  // belongs in MemoryPal.
  "test/contracts/git/lifecycle-hook-checkout-boundary.test.ts": {
    count: 6,
    reason: "70.2s/6 tests -> 27.5s/2; policy moved to MemoryPal, and the separate git-argument-contract test was folded into the run-once test, which already asserted the same marker line over the same state",
  },
  "test/contracts/reconcile/lifecycle-hook-boundary.test.ts": {
    count: 5,
    reason: "54.7s/6 tests -> 20.5s/2; policy moved to MemoryPal, and the run-once, JSON-envelope and no-rerun tests were folded into one, since a fast-forward pull followed by an up-to-date pull is a single state progression",
  },
  "test/contracts/reconcile/lifecycle-hook-config-journal.test.ts": {
    count: 4,
    reason: "27.9s/3 tests -> 8.8s/1; the config-list and config-disabled cases moved to test/component/lifecycle-hook-policy.test.ts. What remains drives a real pull to prove the hook process runs and is journalled with its exit code",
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
          `    WHY THIS FAILS: test/contracts runs on the production PAL, so every git call here is a real\n` +
          `    process costing roughly 90ms. A contract is meant to assert what real git does, not to\n` +
          `    re-enact an sd lifecycle. Driving a lifecycle here pays that tax dozens of times to prove\n` +
          `    behaviour that has nothing to do with the git boundary.\n` +
          `    THE TEST: if the assertion stays true when git's clean/smudge/eol/attribute filters are the\n` +
          `    identity, it is a scenario and does not belong on the production PAL.\n` +
          `    CORRECT FIX: move the scenario to a MemoryPal component test under test/component/, keeping\n` +
          `    only the git-boundary assertion here. Split rather than delete: the boundary card stays, the\n` +
          `    lifecycle moves.\n` +
          `    IF IT IS GENUINELY A BOUNDARY: add an INTENTIONAL_BOUNDARY entry in this file naming the\n` +
          `    real-git behaviour MemoryPal cannot model (a hook process, a filter, a buffer cap).\n` +
          `    DO NOT add a KNOWN_DEFERRED entry for new work. That bucket is the burndown ledger for debt\n` +
          `    that predates this guard, not a place to park new violations.`,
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
          stale.push(
            `${bucket} lists ${rel}, which no longer exists.\n` +
              `    CORRECT FIX: delete the entry. A waiver outliving its file hides whether the debt was\n` +
              `    actually migrated or the contract was simply dropped, and a stale entry silently\n` +
              `    reserves budget nothing is using.`,
          );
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
            ? `${bucket} ${rel}: runSd calls grew ${waiver.count} -> ${actual}.\n` +
              `    A waived contract must not take on MORE scenario work; the waiver was a snapshot of\n` +
              `    existing debt, not a licence to add to it.\n` +
              `    CORRECT FIX: move the new scenario work to a MemoryPal component test under test/component/.\n` +
              `    DO NOT raise the recorded count to match. That converts a one-time exception into a\n` +
              `    growing allowance and is how contracts reached 55% of suite work.`
            : `${bucket} ${rel}: runSd calls shrank ${waiver.count} -> ${actual}. That is the intended direction.\n` +
              `    CORRECT FIX: set the recorded count to ${actual}, and delete the entry entirely once the file\n` +
              `    is at or under ${MAX_RUNSD_CALLS} calls.`,
        );
      }
    }
    assert.deepEqual(drifted, [], `waiver counts no longer match the source:\n  ${drifted.join("\n  ")}`);
  });

  it("records how much scenario debt is left to migrate", () => {
    const remaining = Object.keys(KNOWN_DEFERRED).length;
    if (remaining === EXPECTED_DEFERRED) {
      return;
    }
    // A bare "expected N, got M" invites the reader to re-point the constant at
    // whatever the new number is, which is exactly how a ratchet rots. Paying
    // debt down and taking debt on are different acts, so they get different
    // instructions.
    const paidDown =
      `Scenario debt went DOWN: ${EXPECTED_DEFERRED} -> ${remaining}. That is the intended direction.\n` +
      `    CORRECT FIX: set EXPECTED_DEFERRED to ${remaining} in this file. The target is 0.`;
    const tookOn =
      `Scenario debt went UP: ${EXPECTED_DEFERRED} -> ${remaining}. A contract that drives an sd lifecycle\n` +
      `    was added or waived. Contracts run on the production PAL, where every git call is a real process\n` +
      `    of roughly 90ms, so this is the single biggest driver of suite time.\n` +
      `    CORRECT FIX: move the scenario to a MemoryPal component test under test/component/ and leave only\n` +
      `    the git-boundary assertion in the contract, then drop its KNOWN_DEFERRED entry.\n` +
      `    DO NOT raise EXPECTED_DEFERRED to make this pass. This counter exists to make new debt visible;\n` +
      `    raising it silences the only signal that the ledger grew.`;
    assert.fail(remaining < EXPECTED_DEFERRED ? paidDown : tookOn);
  });
});
