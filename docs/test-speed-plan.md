# Test suite speed: standing plan

`npm run test` is dominated by 49 contract files. This document is the standing
plan for reducing that, so the work can be picked up piecemeal without
re-deriving the analysis each time.

Enforcement lives in three files and is described in
[Regression control](#regression-control). Read that before adding any test.

## Where the time goes

Measured 2026-07-31 on a 22-core Windows machine at concurrency 8.

| Lane | Files | Aggregate work | Wall, alone |
| --- | ---: | ---: | ---: |
| unit + component (MemoryPal, no real git) | 330 | 342s | **43s** |
| contracts (production PAL, real git) | 49 | ~590s | **88s** |
| full suite | 379 | ~935s | ~127s |

The two lanes are almost perfectly additive: 43s + 88s ≈ 127s observed.

At concurrency 8 the makespan is bounded by `sumDur / 8`, so aggregate work is
what matters, not the length of any single file.

## What a target costs

Non-contract work alone is 342s, so a 45s target leaves **18s of aggregate work
for all 49 contract files**, about 0.36s each. At the measured ~460ms per git
spawn under suite load that is under one spawn per file, against 933 today.

| Contract lane | sumDur | Makespan |
| ---: | ---: | ---: |
| ~590s (today) | ~935s | ~117s bound, ~127s observed |
| 280s | 622s | 78s |
| 150s | 492s | 62s |
| 50s | 392s | 49s |
| 18s | 360s | 45s |

**45s is not reachable while contracts run real git under `npm run test`.** It is
arithmetically equivalent to removing the lane. Reaching it would require
reversing the standing decision that all tests run under one command. A realistic
end state for the plan below is **62-78s**.

## Ruled out, with evidence

Do not re-propose these without new evidence.

- **Raising concurrency.** Measured c8 127s wall / 803s aggregate, c12 128s /
  981s, c16 130s / 1111s. Extra workers bought nothing in wall time and inflated
  total work 38% through contention. Concurrency stays at 8.
- **Splitting oversized contract files.** The aggregate bound (117s) exceeds the
  longest file (100s), so aggregate work is binding, not the critical path.
  Splitting reduces the critical path without reducing aggregate work. Revisit
  only below ~100s of makespan.
- **Removing soda's guard hooks from fixtures.** Implemented and measured:
  neutral to slower under alternating A/B. No shipped `sd` command fires the
  `reference-transaction` hook, so there was no tax to remove. See POR
  `soda-git-hook-tax-test-speedup`.

## The work, in priority order

Ranked by `soloMs` from `test/contracts/ledger.json`, which is the live source.
Refresh costs with:

```
node test-results/compiled/test/run.mjs --precompiled "test/contracts/**/*.test.ts"
```

Each item is independent. Take one, prove it, land it, stop.

1. **`reconcile/lifecycle-hook-boundary.test.ts`** — the largest remaining item.
   Fold the post-merge arms onto one fixture and one pull progression, mirroring
   the checkout-boundary fold below.
2. **`reconcile/lifecycle-hook-config-journal.test.ts`** — only the journalled
   hook exit code needs real git; move remaining flag/config policy to
   `test/component/lifecycle-hook-policy.test.ts`.
3. **`revert/large-blob-restore-contract.test.ts`** — the boundary is the sync
   buffer cap; the restore lifecycle around it is scenario.
4. **`revert/haverev-recorded-forms.test.ts`** and
   **`revert/apply-revert-haverev.test.ts`** — trim the sd lifecycle driving.
5. **`revert/case-collision.test.ts`**, **`diff/batched-attribution.test.ts`**,
   **`vdiff/vdiff-nonblocking-subprocess.test.ts`** — smaller; the vdiff one
   likely reclassifies to `boundary` once trimmed.

Three files are permanently pinned and are **not** work items:
`phantom-dirty-fast-forward`, `finish-blob-guarantee`, and
`interlock-coexistence-contract`. Their `why` in the ledger says what only real
git can show.

### The pattern that works

Landed 2026-07-31 on `git/lifecycle-hook-checkout-boundary.test.ts`:
**76 spawns → 44, 36.1s → 24.6s solo**, every assertion preserved.

Two tests each rebuilt a whole fixture and ran the same expensive scenario,
differing only in the hook body. They became one test over one fixture and one
stream, swapping the hook body mid-scenario, because a moving switch out and a
moving switch back are a single state progression. The nonzero-exit half runs
first so it still ends on the default branch, preserving its HEAD assertion
exactly.

Look for the same shape elsewhere: **repeated fixture construction across tests
in one file that observe the same state progression.**

## How to prove a change

Full-suite wall time is **not** a valid instrument here. This machine varies up
to 2x on identical code; a single before/after pair produced a false 26% result
during this investigation.

1. Prefer **spawn count**. It is exact and does not move with load.
2. For timing, run one file alone, alternating old and new, at least 3 rounds
   each. Report medians and ranges. Reject if the ranges overlap.
3. Land the change only if pass/fail output is unchanged and no assertion was
   weakened.

## Regression control

Three files, each with a different job. All three must agree.

| File | Enforces |
| --- | --- |
| `test/contracts/ledger.json` | which files may live in the lane, plus their costs |
| `test/unit/contract-ledger.test.ts` | the ledger matches disk exactly, in both directions |
| `test/perf-budgets.json` | per-file and lane spawn ceilings |

**Adding a contract test fails the build** until it is entered in the ledger with
a class and either a `why` (boundary) or a `plan` (debt). **Deleting one fails**
until its entry is removed. The lane cannot grow, or silently rot, by accident.

The lane ceiling only ever ratchets **down**. It grows only through a
`ceilingRaises` entry carrying spawns, date, reason and approver, so an increase
cannot happen without a justification in the same diff.

Costs in the ledger are advisory and used for ranking only. They are never gates,
because wall time on a loaded machine moves 2-3x and would make the guard flaky.
