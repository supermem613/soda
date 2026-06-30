# Blackbox command log

soda records `sd` command activity in a local-only, on-disk append-only log under
`<repo>/.sd/blackbox`. The log is never transmitted or collected. It stores raw
command data with no redaction, so treat it like any other local developer file.

The log exists for local forensics: diagnosing hangs, crashes, and failed
commands. It also provides the command history needed for local recovery audits
and for undo and redo of captured sd operations.

## Recovery principle

The blackbox is the forensic timeline, not the whole backup. It should answer
"what command happened, from which worktree/stream, and what compact state
pointers changed?" It must not be the only place where recoverable state lives.

Recovery has two layers:

1. **Blackbox evidence**: command begin/end records with recovery metadata:
   repo/workspace, worktree, stream, sidequest, head/ref, and compact state
   pointers. Use `sd blackbox query` to find the likely cause of a failure.
2. **State archives**: `sd recovery export` / `sd recovery import` carry the
   authoritative soda metadata and pending worktree bytes needed to restore
   work elsewhere. A state archive still requires the matching git objects/refs;
   blackbox cannot re-create missing git commits.

Undo and redo are current local snapshot recovery for captured local sd
operations. The blackbox remains the forensic timeline. Undo snapshots are local
workspace recovery data, not remote backup. They cannot recover missing git
objects, cannot undo external non-sd edits made after an operation, do not use
`outputPreview` as state, and do not make stack-management or read-only commands
into undoable operations.

Do not rebuild state from `outputPreview`. It is capped, formatted stdout and
can change between soda versions.

## What is captured

Each captured command writes:

- `begin`: write-ahead before the command runs, with `command`, `argv`, `cwd`,
  `worktree`, `pid`, `ts`, and optional `recovery` metadata.
- `end`: after the command finishes or errors, with `status`, `exitCode`,
  `durationMs`, `outputPreview`, and optional `recovery` metadata.

A hang is a `begin` record with no matching `end` record.

If a command reaches the CLI boundary without a blackbox begin record (for example, a non-exempt command that bypasses the runtime capture funnel), the CLI emits a nonfatal warning and writes a fallback `sentinel` record to the blackbox sink so the absence of begin/end evidence is still visible locally.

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

## Undo/redo coverage classification

Undo/redo coverage is a separate classification from blackbox capture. Commands are
classified in `test/fixtures/undoRedoCoverage.ts` as `cycle-covered`,
`read-preserves-redo`, `explicit-exception`, or `exempt`, and the guard in
`test/unit/undo-redo-coverage.test.ts` enforces that manifest. Explicit
exceptions must name the workflow they skip (network reconciliation/publish,
bootstrap repository creation/connection, sidequest orchestration,
merge-conflict state transitions, recovery tooling, configuration edits, or
artifact pack/apply workflows) instead of relying on a blanket "outside
coverage" clause.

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
- `sd blackbox query [--worktree W] [--stream S] [--sidequest S] [--command C] [--status ok|error] [--since ISO] [--limit N]`
- `sd blackbox export --output blackbox.zip`
- `sd blackbox import --from blackbox.zip`
- `sd blackbox latest`

`blackbox import` restores a diagnostic copy of the ring. It does not mutate repo
or workspace state.
