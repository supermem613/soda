# vdiff performance reporting

`sd vdiff` can optionally gather performance data when you pass `--perf <file>`.

- The capability is opt-in. By default, `sd vdiff` does not write a perf report and does not POST client perf events unless `--perf` is supplied.
- The feature is controlled by the CLI flag only. It does not read any environment variables.
- In live mode, the `/perf` route is token gated. Perf data is accepted only when the request carries a valid token.
- Client-side perf events are emitted only when `perfEnabled` is true, which is enabled by `--perf`.
- Server-side route spans are recorded for vdiff request handling and included in the generated report.
- Top-level `boot` and `stream` spans enclose the awaited command work, so they are the spans to use when comparing end-to-end `sd vdiff` command cost. Speedify should inspect the largest nested span under `boot`/`stream` to find the dominant work item.
- Nested span names include `runtime:build-context`, `runtime:command`, `vdiff:get-bundle`, `vdiff:diff-result-set`, `vdiff:stream-preview`, `vdiff:merge-records`, `vdiff:enrich-meta`, `vdiff:resolve-content-references`, and `vdiff:html-write`.
- Stream-preview blob reads are now batched. A prior probe was about 9.7s; the current median is about 4.8s, even after including candidate files. `vdiff:stream-preview` remains the span to watch for future stream work.
- The report is written as JSON. The top-level object contains:
  - `schemaVersion`: currently `1`
  - `phases`: timed spans with `name`, `startMs`, `endMs`, `durationMs`, and optional `payload`
  - `events`: instant events with `name` and optional `payload`
- Example commands:
  - `sd vdiff --stream . --perf <file>`
  - `sd vdiff --stream . --html <file> --perf <file>`
