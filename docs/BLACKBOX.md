# Blackbox command log

soda records `sd` command activity in a local-only, on-disk append-only log under
`<repo>/.sd/blackbox`. The log is never transmitted or collected. It stores raw
command data with no redaction, so treat it like any other local developer file.

The log exists for local forensics: diagnosing hangs, crashes, and failed
commands. It also provides the command history needed for future undo and redo
work.

## What is captured

Each captured command writes:

- `begin`: write-ahead before the command runs, with `command`, `argv`, `cwd`,
  `worktree`, `pid`, and `ts`.
- `end`: after the command finishes or errors, with `status`, `exitCode`,
  `durationMs`, and `outputPreview`.

A hang is a `begin` record with no matching `end` record.

## Capture contract

Any command routed through `runCommand(name, globals, fn)` or
`runMutatingCommand(name, globals, action, fn)` in `src/runtime.ts` is captured
automatically. Capture is keyed on the command `name` passed to that funnel.

`vdiff` repo mode is captured normally. Its standalone render mode
(`--from-diff`, `--bundle`, or `--stdin`) intentionally bypasses capture because
it only renders an already-captured diff bundle and does no repo work.

`config` is captured by its standalone handler because it may run outside a repo
with `--profile` and cannot always use the context-building command funnel.

The authoritative in-memory exemption list is
`src/blackbox/captureContract.ts` (`BLACKBOX_CAPTURE_EXEMPT`). Current
exemptions:

- `status`: deliberately ultra-light snapshot on the shell-prompt hot path.
- `update`: self-update with git pull, npm install, and rebuild.
- `schema`: static command catalog emit that does no repo work.
- `doctor`: read-only health check records nothing; only `doctor --fix` mutates the sidequest root and is captured at runtime.
- `help`: usage text handled by commander.
- `blackbox`: reads the recorder and intentionally avoids self-noise.

## Rule for adding or changing commands

Route every new or changed command through `runCommand` or
`runMutatingCommand`, then add a sample invocation to
`test/fixtures/blackboxCoverage.ts`.

If a command must bypass the funnel, add an explicit exemption with a reason to
`BLACKBOX_CAPTURE_EXEMPT` in `src/blackbox/captureContract.ts`. The coverage
fixture re-exports that product list. The `blackbox-coverage` unit and e2e tests
enforce classification, and the e2e harness fails any successful non-exempt
command that produced no blackbox record.

## Size limits

The ring is bounded by these config keys:

- `blackbox.ringMaxBytes`: total retained bytes. Default: 64 MB.
- `blackbox.segmentMaxBytes`: per-segment size before rotation. Default: 4 MB.
- `blackbox.outputPreviewCapBytes`: maximum stored output preview. Default: 32 KB.

## Read commands

- `sd blackbox show [--limit N]`
- `sd blackbox latest`
