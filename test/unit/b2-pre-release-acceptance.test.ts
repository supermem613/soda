import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, it } from "node:test";
import { getRepositoryRoot } from "../support/repoRoot.js";

const repositoryRoot = getRepositoryRoot();
const acceptancePath =
  "test/contracts/dsl/lane-transitions/b2-pre-release-acceptance.json";
const unitSuitePath = "test/unit/contract-lane-transition.test.ts";
const deferredGuardPath = "test/unit/no-scenario-in-contracts.test.ts";

type Proof =
  | { kind: "unit-test-name"; value: string }
  | { kind: "standing-verifier"; value: string }
  | { kind: "path-exists"; value: string }
  | { kind: "path-absent"; value: string }
  | { kind: "expected-deferred-count"; value: number }
  | { kind: "known-deferred-keys"; value: string[] }
  | { kind: "release-boundary-matches-known-deferred"; value: boolean };

interface AcceptanceRow {
  id: string;
  criterion: string;
  proofs: Proof[];
}

interface AcceptanceMatrix {
  schemaVersion: number;
  releaseBoundary: {
    outOfScopeKnownDeferred: string[];
  };
  rows: AcceptanceRow[];
  liveTargets: {
    parentSpawns: number;
    descendantSpawns: number;
    tests: number;
    files: number;
  };
}

function readJson<T>(relativePath: string): T {
  return JSON.parse(readFileSync(join(repositoryRoot, relativePath), "utf8")) as T;
}

function extractExpectedDeferred(source: string): number {
  const match = source.match(/const EXPECTED_DEFERRED\s*=\s*(\d+)\s*;/u);
  assert.ok(match, "EXPECTED_DEFERRED declaration missing");
  return Number(match[1]);
}

function extractKnownDeferredKeys(source: string): string[] {
  const block = source.match(
    /const KNOWN_DEFERRED:\s*Record<string,\s*Waiver>\s*=\s*\{([\s\S]*?)\n\};\s*\n\s*const EXPECTED_DEFERRED/u,
  );
  assert.ok(block, "KNOWN_DEFERRED block missing");
  const keys = [...block[1].matchAll(/^\s*"([^"]+)":\s*\{/gmu)].map((m) => m[1]);
  return keys;
}

describe("b2 pre-release acceptance matrix", () => {
  it("machine-checks every B2 acceptance row against live proofs", async () => {
    const matrix = readJson<AcceptanceMatrix>(acceptancePath);
    assert.equal(matrix.schemaVersion, 1);
    assert.equal(matrix.rows.length, 6);

    const unitSource = readFileSync(join(repositoryRoot, unitSuitePath), "utf8");
    const deferredSource = readFileSync(
      join(repositoryRoot, deferredGuardPath),
      "utf8",
    );
    const expectedDeferred = extractExpectedDeferred(deferredSource);
    const knownDeferredKeys = extractKnownDeferredKeys(deferredSource);

    const verifier = await import("../../scripts/verify-contract-obligations.js");
    assert.doesNotThrow(() => verifier.verifyLaneTransitionSet(repositoryRoot));

    const standingRan = new Set<string>();

    for (const row of matrix.rows) {
      for (const proof of row.proofs) {
        switch (proof.kind) {
          case "unit-test-name":
            assert.match(
              unitSource,
              new RegExp(
                `it\\(\\s*[\"']${proof.value.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}[\"']`,
                "u",
              ),
              `${row.id}: missing unit proof ${proof.value}`,
            );
            break;
          case "standing-verifier":
            if (!standingRan.has(proof.value)) {
              assert.equal(proof.value, "verifyLaneTransitionSet");
              assert.doesNotThrow(() =>
                verifier.verifyLaneTransitionSet(repositoryRoot),
              );
              standingRan.add(proof.value);
            }
            break;
          case "path-exists":
            assert.equal(
              existsSync(join(repositoryRoot, proof.value)),
              true,
              `${row.id}: missing path ${proof.value}`,
            );
            break;
          case "path-absent":
            assert.equal(
              existsSync(join(repositoryRoot, proof.value)),
              false,
              `${row.id}: path must be absent ${proof.value}`,
            );
            break;
          case "expected-deferred-count":
            assert.equal(expectedDeferred, proof.value);
            assert.equal(knownDeferredKeys.length, proof.value);
            break;
          case "known-deferred-keys":
            assert.deepEqual([...knownDeferredKeys].sort(), [...proof.value].sort());
            break;
          case "release-boundary-matches-known-deferred":
            assert.equal(proof.value, true);
            assert.deepEqual(
              [...matrix.releaseBoundary.outOfScopeKnownDeferred].sort(),
              [...knownDeferredKeys].sort(),
            );
            break;
          default: {
            const _exhaustive: never = proof;
            assert.fail(`unknown proof kind: ${JSON.stringify(_exhaustive)}`);
          }
        }
      }
    }

    const perf = readJson<{
          contracts?: { laneFileCount?: number; laneDescendantSpawns?: number };
        }>("test/perf-budgets.json");
        const ledger = readJson<{
          laneSpawns?: number;
          files?: Record<string, { tests?: number }>;
        }>("test/contracts/ledger.json");
        assert.equal(perf.contracts?.laneFileCount, matrix.liveTargets.files);
        assert.equal(
          perf.contracts?.laneDescendantSpawns,
          matrix.liveTargets.descendantSpawns,
        );
        assert.equal(ledger.laneSpawns, matrix.liveTargets.parentSpawns);
        const ledgerFiles = ledger.files ? Object.keys(ledger.files).length : 0;
        assert.equal(ledgerFiles, matrix.liveTargets.files);
        const ledgerTests = Object.values(ledger.files ?? {}).reduce(
          (sum, row) => sum + (row.tests ?? 0),
          0,
        );
        assert.equal(ledgerTests, matrix.liveTargets.tests);
      });
    });
