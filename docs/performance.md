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
