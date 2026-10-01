# Test performance

## Review file-nav microbench

Large-review shared nav cost (200–2000 files) is measured by
`scripts/bench-review-file-nav.ts` and guarded by
`test/unit/review-file-nav-latency.test.ts`. Refresh the committed baseline
after intentional index/nav changes:

```bash
node --import tsx scripts/bench-review-file-nav.ts --json --baseline-out test/fixtures/review/file-nav-latency-baseline.json
```

## Gate

`npm run ci` is the only full gate.

Contract production-PAL git spawns must **exactly** match `test/contracts/ledger.json` per file (over or under fails). Lane ceiling lives in `test/perf-budgets.json`.

Refresh measured spawns after a full green ci:

```bash
npm run ci
node scripts/refresh-contract-ledger.mjs
```

## Coverage minimum

`test/contracts/spawn-coverage-minimum.json` annotates each measured contract git call as BOUNDARY, PRODUCT, SETUP, or DUPLICATE. Use it to strip fixture tax and share setup. Do not grow seal or roadmap theater around it.

## Intentional real-git contracts

`test/unit/no-scenario-in-contracts.test.ts` holds `INTENTIONAL_BOUNDARY` waivers for contracts that must stay on real git. Empty `KNOWN_DEFERRED` means no scenario debt left in contracts.

## Evidence contract and admission

`scripts/performance-evidence.mjs` defines the versioned evidence contract.
`test/fixtures/performance/phase-admission.json` records the Phase 23-29
Codify-admission map, and `test/unit/performance-evidence.test.ts` validates
the committed map and the required-CI promotion checks. Unknown evidence is
explicit and keeps its decision blocked; no numeric budget is implied by the
map.

Evidence follows this split-lane measurement lifecycle:

1. **Collect** decision-linked observations for a named workload and fixture
   hash, with environment metadata, raw observations, and a distribution.
2. **Classify** the evidence as measured, provisional, inherited, or unknown.
3. **Stabilize** the workload, fixture, correctness oracle, recovery oracle,
   probe, and environment before treating a run as comparable.
4. **Ratify** a provisional budget only after its provenance and decision
   owner accept the evidence.
5. **Enforce** only evidence that passes the required-CI admission checks.
6. **Recalibrate** or de-promote when a trigger changes the workload, fixture,
   environment, distribution, oracle, or regression sensitivity; rollback is
   available when the evidence is no longer trustworthy.

The required-CI lane is a blocking signal for evidence with resolved
decision or invariant linkage, correctness and recovery oracles, ownership and
exception authority, raw observations and distribution, measured
instrumentation overhead, and controlled known-regression sensitivity.
Scheduled-characterization is the non-blocking lane for collecting and
stabilizing evidence, including evidence whose limit is still unknown.
The `none` lane records evidence without enforcement.

Probe validation must show that the probe measures the declared metric,
preserves the correctness and recovery oracle, records overhead, and detects a
controlled known regression. Noisy or underpowered runs are inconclusive and
must not promote a limit. The evidence owner and exception authority must be
named before admission; promotion and de-promotion rules plus recalibration or
rollback triggers remain part of the record.

`npm run ci` remains the only full green gate. Contract production-PAL git
spawns must still exactly match the spawn ledger per file; the one-full-gate
rule and spawn-ledger authority are unchanged.
