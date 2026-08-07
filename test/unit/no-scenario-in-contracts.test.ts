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

// A DECISION: this map is the permanent record that a contract's coupling to
// real git is deliberate. An entry may sit at or above the sd-call budget; where
// it exceeds that budget, the entry waives the budget and records which git
// behaviour justifies keeping the contract pinned to real git. Every entry must
// name the git behaviour that justifies it rather than any cost.
const INTENTIONAL_BOUNDARY: Record<string, Waiver> = {
  "test/contracts/reconcile/phantom-dirty-fast-forward.test.ts": {
    count: 3,
    reason: "Under core.autocrlf=true, real git status reports a tracked file modified when its committed blob is LF-normalized and its worktree bytes are raw LF, while git diff --quiet HEAD is empty, and native git merge --ff-only refuses the fast-forward soda's model considers safe. MemoryPal cannot reproduce that disagreement because memgit status hashes the cleaned worktree bytes through hashWorktreeEntry -> cleanForPath -> hashBlobNoWrite and compares them to the index blob, matching git diff's normalization, so status and diff cannot disagree there. The three sd calls are the minimum needed to observe it: push creates the divergence, status proves soda calls the phantom-dirty tree clean, and pull proves the fast-forward survives what native ff-only refuses.",
  },
  "test/contracts/materialize/finish-blob-guarantee.test.ts": {
    count: 2,
    reason: "Under core.autocrlf=true, this card pins soda's finish cleanliness gate (pathEqualsHead) against real git's own clean/smudge/eol filter implementation and real blob identity: the fixture commits a sidequest tip to real git, resolves the resulting blob OID with git rev-parse, and proves finish folds that same committed blob even when the worktree bytes differ only by EOL form. That agreement is observable only against real git because MemoryPal is a model of that same filter behaviour; running this assertion against MemoryPal would compare the model against itself rather than against git's implementation and real object identity. The fixture also uses real git object and ref writes/reads via git add, git commit, update-ref, and rev-parse to produce the committed tip blob OID the assertion compares.",
  },
};

// DEBT: scenario execution that has not been migrated yet. This is the burndown
// ledger for the contract restructuring. Its terminal state is empty; nothing
// should ever be added here without a migration plan. Kept separate from
// INTENTIONAL_BOUNDARY so debt can never be mistaken for a decision.
const KNOWN_DEFERRED: Record<string, Waiver> = {
  "test/contracts/revert/apply-revert-haverev.test.ts": {
    count: 5,
    reason: "11.5s/2 tests -> 5.4s/1; the edit and the delete now travel in one pack, so apply re-applies both and revert undoes both over one repository. Stays on real git: it guards a have-revision resolving to a commit instead of a blob, which is real-git object-model behaviour",
  },
  "test/contracts/diff/batched-attribution.test.ts": {
    count: 3,
    reason: "14.3s/3 tests -> 4.9s/1; nested paths, the wide changelist and the oversized file now go through ONE batch, which tests attribution harder rather than less. Stays on real git: the subject is soda splitting real batched diff output, which MemoryPal cannot stand in for",
  },
  "test/contracts/revert/haverev-recorded-forms.test.ts": {
    count: 4,
    reason: "10.7s/2 tests -> 5.1s/1; the assign-side and pack-side form checks share one repository, and the assign side now covers an edit, an add and a delete rather than a single edit",
  },
  "test/contracts/revert/large-blob-restore-contract.test.ts": {
    count: 4,
    reason: "large-blob restore lifecycle; the boundary is the sync buffer cap, the rest is scenario",
  },
  "test/contracts/vdiff/vdiff-nonblocking-subprocess.test.ts": {
    count: 4,
    reason: "spawns a real detached child; likely reclassifies to INTENTIONAL_BOUNDARY once trimmed",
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
    count: 5,
    reason: "36.1s/2 tests -> 24.6s/1 and 76 spawns -> 44, measured by alternating same-scope A/B over 3 rounds each with non-overlapping ranges. Both halves now ride one fixture and one stream, because a moving switch out and a moving switch back are a single state progression; the nonzero-exit half runs first so it still ends on the default branch. What remains is real sh.exe post-checkout hook processes, which cannot move to MemoryPal",
  },
  "test/contracts/reconcile/lifecycle-hook-boundary.test.ts": {
    count: 4,
    reason: "91 spawns -> 57 after moving the already-up-to-date pull policy arm to MemoryPal. The production contract keeps one fast-forward pull and a second fast-forward pull after the hook body is swapped for one that exits nonzero; rebuilding a whole repository, bare remote and clone to change one hook body was the cost, while the up-to-date no-hook-entry policy is not. What remains is real sh.exe post-merge hook processes and the fetch/merge boundary, which cannot move to MemoryPal",
  },
  "test/contracts/reconcile/lifecycle-hook-config-journal.test.ts": {
    count: 3,
    reason: "27.9s/3 tests -> 8.8s/1; the config-list and config-disabled cases moved to test/component/lifecycle-hook-policy.test.ts. Setup-only sd push was replaced by direct bare clone, reducing 36 to 26 Git spawns, while the real pull and journalled hook exit-code boundary remain. What remains drives a real pull to prove the hook process runs and is journalled with its exit code",
  },
};

const EXPECTED_DEFERRED = 9;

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
      offenders.push(`${rel} makes ${count} runSd calls (budget ${MAX_RUNSD_CALLS})`);
    }
    assert.deepEqual(offenders, [], `scenario execution leaked into contracts: ${offenders.join("; ")}`);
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
