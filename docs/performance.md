# Performance

Performance work uses the Rust benchmark and integration fixtures. Measure the
target workload before adding a budget, timeout, retry count, or buffer limit.
Record the measured workload next to the limit and keep correct usage below it.

The release gate must not depend on the retired TypeScript bundle, compiled
TypeScript tests, or a Node subprocess baseline. Product process boundaries are
defined in [`REPLACEMENT-CONTRACT.md`](./REPLACEMENT-CONTRACT.md).
