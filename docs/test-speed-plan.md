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

The measured 2026-08-09 post-config-journal PAL result is 809 parent Git spawns,
27 descendant spawns, 80 tests, 46 files, and zero unrecorded spawns. The prior
2026-08-07 post-diff-batched state was 869/27/81/47. The combined
`diff-dir-nested` case in `test/contracts/git/diff-noindex-parity.test.ts` is
the residual real-Git parity boundary, covering the nested line-count append
and repeated `util.ts` basenames at multiple target depths. Measurement
provenance is tracked inline in `test/contracts/ledger.json` and
`test/perf-budgets.json`, not by a test-results path.

At concurrency 8 the parallel makespan is bounded by `sumDur / 8`, so aggregate
work is what matters outside explicit production-PAL serial sections. The
detached-worker `vdiff-nonblocking-subprocess` contract runs without another
production contract because concurrent real-process load made readiness timing
nondeterministic and leaked workers after assertion failures. MemoryPal tests
continue in parallel, so the isolation does not add a global serial section.

## What a target costs

Non-contract work alone is 342s, so a 45s target leaves **18s of aggregate work
for all 49 contract files**, about 0.36s each. At the measured ~460ms per git
spawn under suite load that is under one spawn per file, against 892 today.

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

Ranked by `gitMs` from `test/contracts/ledger.json`, which is the live source.
Refresh it from **one** full gate only:

```
npm run ci
node scripts/refresh-contract-ledger.mjs
```

Do **not** run a standalone full `test/contracts/**` lane as green proof or as a
second suite before/after `npm run ci`. `npm run ci` is the only complete gate
and already executes every contract file once. A contract-only lane doubles
real-git cost and still leaves unit/component unproven.

The refresh preserves `class`, `why` and `plan` verbatim and moves only the
measured fields, then re-sorts the file by cost so the top row is the next
target. It reports any spawn count that moved and refuses a partial write.

**Rank by cost, not by spawn count.** The two are decoupled: `git/sparse-contract`
costs ~30s on 15 spawns (~2000ms each) while `revert/case-collision` costs ~28s on
40 spawns (~700ms each). A file can sit inside the per-file spawn budget, and so
be classed `lean`, while still being among the most expensive in the lane. Git is
82-99% of every contract file's wall time, so `gitMs` is the honest ranking.

Each item is independent. Take one, prove it, land it, stop.

1. **`git/lifecycle-hook-checkout-boundary.test.ts`** — now the top remaining
   debt item. Remaining cost is real sh.exe post-checkout hook processes; next
   lever is fewer moving switches, not the assertions.
2. **`revert/large-blob-restore-contract.test.ts`** — the boundary is the sync
   buffer cap; the restore lifecycle around it is scenario.
3. **`revert/haverev-recorded-forms.test.ts`** and
   **`revert/apply-revert-haverev.test.ts`** — trim the sd lifecycle driving.
4. **`revert/case-collision.test.ts`** and
   **`vdiff/vdiff-nonblocking-subprocess.test.ts`** — smaller; the vdiff one
   likely reclassifies to `boundary` once trimmed.
5. **The expensive `lean` files** — `materialize/pack-facet-form`,
   `git/sparse-contract`, `doctor/case-collision`,
   `git/basic-conflict-contract`, `materialize/materialize-eol`. None carries a
   waiver, so none was previously visible as work, yet each costs about as much
   as a mid-sized debt item. Check whether each is doing more setup than its
   assertion needs before reclassifying it.

`reconcile/lifecycle-hook-boundary.test.ts` exited KNOWN_DEFERRED on 2026-08-09
via setup-trim (runSd 4 -> 2, solo measure spawns 57 -> 41 and ~86s -> ~18s) and
is now class `boundary`. Sealed attributed spawns stay 57 until productized
setup-trim absorption.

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

Landed 2026-07-31 on `reconcile/lifecycle-hook-boundary.test.ts`:
**91 spawns → 68, 26.3s → 21.9s solo**, every assertion preserved.

Same shape, smaller cut. The two tests became one fast-forward pull, one
up-to-date pull, then a second fast-forward pull with the hook body swapped for
one that exits nonzero. What was removed is a second repository, bare remote and
clone built only to change one hook body; what had to be added back is a second
upstream advance, because a second fast-forward needs somewhere to fast-forward
to. That is why this fold returns 25% and the checkout one returned 42%: a
switch back needed no new state, a second pull does.

Look for the same shape elsewhere: **repeated fixture construction across tests
in one file that observe the same state progression.**

Landed 2026-08-09 PAL exit for `reconcile/lifecycle-hook-config-journal.test.ts`:
component journal projection plus residual on-disk journal lifecycleHooks on the
boundary contract. The deferred contract file is gone; scenario debt is 6.

Measured 2026-08-07 on `revert/large-blob-restore-contract.test.ts` with three
interleaved rounds. Setup-only `sd assign`/`sd submit` were replaced with direct Git
add/commit, while `sd status`, `sd revert`, the **257 MiB** size assertion,
and the lead/tail sentinel assertions remain. Baseline elapsed times were
**13,232/12,131/16,065 ms** (median **13,232 ms**); candidate elapsed times were
**6,530/8,826/13,069 ms** (median **8,826 ms**), an improvement of **4,406 ms /
33.30%**. Spawns fell from **28 to 16**; the candidate median duration was
**8,821 ms** and `gitMs` was **4,566 ms**. All runs passed. The entry was
reclassified from debt to boundary, and the scenario waiver was removed.

Measured 2026-08-06 on `reconcile/lifecycle-hook-boundary.test.ts`:
**57 spawns, 85.958s solo, 74.595s git**, with the exact post-merge hook title
used by the targeted report.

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

Five surfaces, each with a different job. The ledger trio must agree, and a
debt campaign must leave a measured outcome receipt.

| File | Enforces |
| --- | --- |
| `test/contracts/ledger.json` | which files may live in the lane, plus their exact measured costs |
| `test/unit/contract-ledger.test.ts` | the ledger matches disk exactly, in both directions |
| `test/run.mjs` | measured spawns match the ledger exactly, per file |
| `test/perf-budgets.json` | per-file and lane spawn ceilings |
| `test/contracts/campaign-outcomes.json` | named KNOWN_DEFERRED exits plus measured `debtSoloMs` and/or `laneSpawns` movement |
| `test/unit/campaign-outcome-kpi.test.ts` | live deferred count and ledger tops match the latest campaign receipt |

### Proven exit shapes

Three productized exits. Prefer them in this order. Do not invent a fourth process layer.

| Shape | When | What moves |
| --- | --- | --- |
| `exact-prefix` | Whole contract is an exact prefix of a kept card | File removed; lane-transition kind `exact-prefix` |
| `pal-relocation` | Scenario can move to MemoryPal; residual real-git card stays | File removed; kind `pal-relocation` with replacement + residual + oracle |
| `setup-trim` | Residual stays on real git; only setup cost drops | File kept; kind `setup-trim` lowers attributed spawns on that file and ratchets baseline |

`lifecycle-hook-boundary` is the standing `setup-trim` proof: runSd setup left, then attributed residual sealed 57 to 41.

**Adding a contract test fails the build** until it is entered in the ledger with
a class and either a `why` (boundary) or a `plan` (debt). **Deleting one fails**
until its entry is removed. The lane cannot grow, or silently rot, by accident.

**Adding a single git call to any existing contract fails the build**, even one
that stays far inside its ceiling. `perFileSpawnBudget` is only an upper bound,
so a file sitting at 18 spawns could previously grow to 40 unnoticed; the ledger
holds the exact last-measured count and the runner compares against it. Verified
by injecting one extra git call into a file with 22 spawns of ceiling slack: all
84 contract tests still passed and the run failed anyway, naming the file and
both numbers.

A decrease never fails. It prints a notice to run the refresh script, because
leaving a win unrecorded keeps the gate looser than the code now warrants.

The lane ceiling only ever ratchets **down**. It grows only through a
`ceilingRaises` entry carrying spawns, date, reason and approver, so an increase
cannot happen without a justification in the same diff.

Costs in the ledger are advisory and used for ranking only. They are never gates,
because wall time on a loaded machine moves 2-3x and would make the guard flaky.
`gitMs` is recorded per file by the runner and is production-PAL only: real git
calls cost 100-460ms so the timing is free against them, while MemoryPal calls
are far cheaper and far more numerous and are deliberately left uninstrumented.
Note that `gitMs` can exceed a file's wall time, because git calls overlap inside
a file through `runAsync`.
