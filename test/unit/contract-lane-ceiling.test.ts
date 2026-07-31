import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

import { effectiveLaneCeiling } from "../run.mjs";

const budgetsPath = fileURLToPath(new URL("../perf-budgets.json", import.meta.url));

interface CeilingRaise {
  spawns: number;
  date: string;
  reason: string;
  approver: string;
}

interface ContractBudget {
  laneSpawnBaseline: number;
  ceilingRaises: CeilingRaise[];
}

function shippedContractBudget(): ContractBudget {
  return JSON.parse(readFileSync(budgetsPath, "utf8")).contracts as ContractBudget;
}

// The contract lane's ceiling is derived, never stored. A stored ceiling can be
// edited upward on its own; a derived one can only grow when someone appends a
// raise that carries its own justification, which is what keeps the cost and the
// reason for it in the same diff.
describe("contract lane ceiling", () => {
  it("derives the enforced ceiling as the ratchet-down baseline plus every reviewed raise", () => {
    const derived = effectiveLaneCeiling({
      laneSpawnBaseline: 683,
      ceilingRaises: [
        { spawns: 4, date: "2026-07-31", reason: "first", approver: "Marcus Markiewicz" },
        { spawns: 6, date: "2026-07-31", reason: "second", approver: "Marcus Markiewicz" },
      ],
    });

    assert.equal(derived.baseline, 683, "the baseline must be reported unchanged");
    assert.equal(derived.raised, 10, "every raise must be summed into the reported total");
    assert.equal(derived.ceiling, 693, "the enforced ceiling must be baseline plus raises");
  });

  it("enforces exactly the baseline when nothing has been raised", () => {
    const derived = effectiveLaneCeiling({ laneSpawnBaseline: 683, ceilingRaises: [] });

    assert.equal(derived.raised, 0);
    assert.equal(derived.ceiling, 683, "an unraised lane must gate on the baseline itself");
  });

  it("keeps the shipped budget's enforced ceiling equal to its own baseline plus raises", () => {
    const contracts = shippedContractBudget();
    const expected = contracts.ceilingRaises.reduce((sum, entry) => sum + entry.spawns, contracts.laneSpawnBaseline);

    assert.equal(effectiveLaneCeiling(contracts).ceiling, expected);
  });

  // Every raise must be attributable, because an unexplained raise is
  // indistinguishable from the silent accretion this budget exists to prevent.
  it("carries a spawn count, date, reason and approver on every shipped raise", () => {
    const contracts = shippedContractBudget();

    for (const [index, entry] of contracts.ceilingRaises.entries()) {
      const where = `contracts.ceilingRaises[${index}]`;
      assert.ok(Number.isInteger(entry.spawns) && entry.spawns > 0, `${where} must claim a positive whole spawn count`);
      assert.match(entry.date, /^\d{4}-\d{2}-\d{2}$/, `${where} must record the date it was granted`);
      assert.ok(entry.reason.trim().length > 0, `${where} must say which behaviour justifies the extra spawns`);
      assert.ok(entry.approver.trim().length > 0, `${where} must name who approved it`);
    }
  });
});
