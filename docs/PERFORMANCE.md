# Performance

Performance work uses the integration fixtures (`tests/`). Measure the target workload before adding any budget, timeout, retry count, or buffer limit, and record that measurement next to the limit so normal usage stays safely below it.

## Runtime performance-breakdown capture

Any `sd` command can return or record a structured JSON timing report:

```bash
sd status -z            # return the report in the JSON result
sd dev perf on          # write a report file for every sd command in this repo
sd dev perf status      # check whether sticky capture is active
sd dev perf off         # disable sticky capture
```

`-z` works alone on any command, at any position, and takes no value. It needs no setup and no `sd dev perf on`. Use `sd dev perf on` only when you cannot add `-z` yourself, such as for commands that an agent, script, or hook runs, or to catch a command that is slow only sometimes. It records every `sd` command in the repository until `sd dev perf off`.

`-z` adds the `schemaVersion` 1 report as the top-level `performance` field, beside `data` or `error`. It writes no file. Text output, such as `sd status -h` or a piped `sd tdiff`, moves to `data.text` in a JSON result. An interactive `sd tdiff -z` returns the JSON result when the session ends. The report cannot include the time to print the result that contains it.

Sticky capture leaves the result unchanged. It writes each report under `<repo>/.sd/perf/` and prints the file path to stderr. A command that ends without a `.sd` directory, such as `sd uninit`, writes its file under `soda-perf` in the system temporary directory. `sd -V` and `sd -h` do not capture.

### Read a report

Each entry in `phases` has `name`, `startMs`, `durationMs`, `selfMs`, `depth`, and `count`. Children follow their parent with a larger `depth`.

1. Sort by `selfMs`. It excludes child phases, so the largest value is the best place to look first.
2. A large `selfMs` on a phase that has children is time without a name. Add a probe there.
3. A `count` above 1 means repeated work, such as many `git:open` or `state:write` calls.

| Prefix | Work |
| --- | --- |
| `runtime:` | Argument parsing, staged-index check, command body, and output |
| `context:` | Workspace load and recovery before the command body |
| `git:` | Repository open, status, diff, history, checkout, index, commit, fetch, and push |
| `state:`, `lock:`, `journal:` | Soda metadata reads and flushed writes, locks, and the command journal |
| `hook:`, `process:` | Hook lookup and execution, and child processes |
| `archive:`, `snapshot:`, `undo:` | DPK, shelf, report, and undo payloads |
| `<command>:` | Steps of one command, such as `submit:`, `shelf:`, `merge:`, and one `doctor:` phase per check |

Probes record the command thread only. Parallel file work appears as the wall time of the phase that started it.

## Opened-file reconciliation fast path

Opened-file reconciliation compares file bytes only for files that could have been consumed by a submit. An edit still based on its current `HEAD` commit or blob stays opened without running a content diff. Candidate comparisons use literal, repository-relative paths so unrelated worktree files are never read.

## Runtime boundary

Performance verification runs directly against the native Rust binary and integration fixtures. Product process boundaries are enforced under [`LINT-POLICY.md`](./LINT-POLICY.md).
