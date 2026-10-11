# Performance

Performance work uses the Rust benchmark and integration fixtures. Measure the
target workload before adding a budget, timeout, retry count, or buffer limit.
Record the measured workload next to the limit and keep correct usage below it.

Opened-file reconciliation compares content only for files that can have been
consumed by a submit. An edit still based on its current HEAD commit or blob
remains opened without a content diff. Candidate comparisons use literal,
repository-relative paths so unrelated worktree content is not read.

The release gate must not depend on the retired TypeScript bundle, compiled
TypeScript tests, or a Node subprocess baseline. Product process boundaries are
defined in [`REPLACEMENT-CONTRACT.md`](./REPLACEMENT-CONTRACT.md).
