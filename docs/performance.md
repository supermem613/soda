# Performance

Performance work uses the Rust benchmarks (`bench/`) and integration fixtures (`tests/`). Measure the target workload before adding any budget, timeout, retry count, or buffer limit, and record that measurement next to the limit so normal usage stays safely below it.

## Runtime performance-breakdown capture

Any `sd` command can record a structured JSON timing trace without altering stdout:

```bash
sd status -z            # capture one command trace into <repo>/.sd/perf/
sd dev perf on          # enable sticky capture for every sd command in this repo
sd dev perf status      # check whether sticky capture is active
sd dev perf off         # disable sticky capture
```

Each capture writes a `schemaVersion` 1 JSON report under `<repo>/.sd/perf/` containing timed `phases` spans and `events`, and prints only the report file path to stderr so stdout remains valid JSON. Inspect `runtime:build-context` and `runtime:command` for end-to-end cost, and `git:<verb>` spans for Git operation cost.

## Opened-file reconciliation fast path

Opened-file reconciliation compares file bytes only for files that could have been consumed by a submit. An edit still based on its current `HEAD` commit or blob stays opened without running a content diff. Candidate comparisons use literal, repository-relative paths so unrelated worktree files are never read.

## Runtime boundary

Performance verification runs directly against the native Rust binary and benchmarks. Product process boundaries are defined in [`REPLACEMENT-CONTRACT.md`](./REPLACEMENT-CONTRACT.md).
