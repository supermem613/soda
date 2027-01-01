# JSON output: the envelope and data-shape law

This document is **normative**. Every `sd` command's output must follow it; a
command that violates a rule here is a bug, not a style preference. It is the
contract new commands learn from so the surface stays consistent and optimal for
the agents that drive it.

soda is **agent-first** and **JSON-only**. The text surfaces are `sd help`,
explicit `-h` screens, the global `sd -V` exception, and the
deliberately human-facing `sd tdiff` review surface. Invalid non-help usage
returns a JSON error envelope. Every other byte a
command writes to stdout is one JSON envelope.

Companion docs: [`PRINCIPLES.md`](./PRINCIPLES.md) (engineering charter),
[`DIFF.md`](./DIFF.md) (the one deliberately flat render stream).

---

## 1. The envelope

Every command emits exactly one JSON envelope on stdout, terminated by `\n`.

**Success:**

```json
{ "ok": true, "command": "opened", "schemaVersion": 2, "timingMs": 12, "data": ... }
```

**Error:**

```json
{ "ok": false, "command": "diff", "schemaVersion": 2, "timingMs": 8, "error": "soda: ...", "hint": "..." }
```

Field rules:

- `ok` — `true` for success, `false` for error. Always first.
- `command` — the invoked command name (e.g. `"opened"`). For commander parse
  errors before a command resolves, it is `"sd"`.
- `schemaVersion` — integer wire-contract version. See §4.
- `timingMs` — integer command execution time. See §3. Appended last before
  `data` so a snapshot diff of `data` stays stable.
- `data` — the payload, present only on success. One of the three shapes in §5.
- `error` / `hint` — present only on error. `error` is the user-facing message.
  `hint` is an optional next-step suggestion string and is omitted when the
  formatter has no hint.
- `missingParameter` / `schema` / `help` — optional usage-error fields that may
  appear on invalid non-help usage envelopes to describe the missing arg or
  point a caller at the relevant schema/help surface. These are not part of the
  base success envelope and are only used on error envelopes.

The base envelope key set is **frozen**. Do not add top-level fields outside the
base success/error shape; usage-error subtypes may add the optional
`missingParameter` / `schema` / `help` fields above. A command may also add an
optional top-level `meta` object when it has something cross-cutting to report.
`meta` is absent from every envelope with no gap. The only shipped `meta` key is
`undoCaptureGap`, whose exact shape is `{ command, eventId, reason }`. `-z` adds
an optional top-level `performance` object as the last field of a success or
error envelope. It is absent without `-z`. Both fields are
additive, so `SCHEMA_VERSION` stays at 2 here; the bump-only-for-breaking-changes
rule is in §11.

## 2. One chokepoint, no exceptions

Staged-index submit refusals keep the existing error text and carry an actionable
`hint` to run `sd doctor fix`, rather than a generic usage hint. `status` retains
`diagnostics: string[]` and adds staged-path guidance. Doctor emits flat issue
records with `name: "git-index-staged"`, `ok: false`, an absolute `path`,
`issueKind` (`staged`, `staged-and-worktree`, `staged-delete`,
`staged-typechange`, or `conflicted`), and an `action` to run `sd doctor fix`.
Plain doctor preserves staging. `sd doctor fix` saves the original index to
`backupPath`, restores the reported paths' index entries to HEAD, and keeps
worktree files unchanged. Successful repairs use `recordType: "fix"`,
`ok: true`, and `fixStatus: "unstaged"`. Staged additions become untracked.
In a repository without a commit, repaired entries are removed from the index.
Conflicted index stages are cleared, but worktree conflict markers remain.
The backup is an exact index snapshot stored in the worktree's Git directory.
Repair errors remain issues and cause a nonzero exit.

There is exactly one place that builds each envelope. All command output routes
through `src/formatters/index.ts`:

| Function | Use |
| --- | --- |
| `formatResult(rs)` | a flat `ResultSet` → `data` is an array of records |
| `formatStructured(r)` | a `StructuredResult` → `data` is set directly |
| `formatResultOrStructured(r)` | the runtime dispatcher (`runCommand` uses this) |
| `formatErrorJson(cmd, sodaError)` | a `SodaError` → error envelope |
| `formatRawError(cmd, msg, hint)` | error sites with no `SodaError` in hand |
| `successEnvelope(cmd, data)` | the shared success builder (e.g. self-update) |

A new emit path **must** route through one of these. Stamping `schemaVersion`
and `timingMs` is the proof obligation that a command is wired correctly — if a
path can hand-write `JSON.stringify({ ok... })`, that path is the bug.

The complete set of emit sites (keep this list whole when adding fields):

1. `src/runtime.ts` `runCommand` → `formatResultOrStructured` (most commands)
2. `formatErrorJson` (the `SodaError` funnel in `runCommand`)
3. `src/commands/schema.ts` (the self-describing catalog; see §9)
4. `src/commands/update.ts` (`successEnvelope` / `formatRawError`)
5. `src/cli-main.ts` (commander parse error → `formatRawError`)
6. `src/cli/route-runner.ts` (commander parse error → `formatRawError`)

`sd schema` is the one envelope exception: it emits the catalog object directly
(it *is* the schema), but still carries `schemaVersion` and `timingMs`.
`sd -V` is the global human-readable text exception.

`sd tdiff` is the terminal-review exception. On an interactive terminal it
owns the screen until the user exits. When redirected, it emits deterministic
sanitized read-only text. Errors still use the JSON error envelope, and
machine-oriented diff data remains available through `sd diff`.

## 3. `timingMs`

- It is `Math.round(performance.now())` read at the emit site. Because
  `performance.now()` measures from process start, this is wall time from process
  entry to output — no start timestamp is threaded anywhere.
- It is **coarse and startup-dominated**: for a short command, fixed Node spawn
  + module load is the majority of the number. Use it for *relative* perf
  tracking across runs, not as a precise handler benchmark.
- It is non-deterministic, so the golden normalizer scrubs it (§10).

## 4. `schemaVersion`

- Bump it on **any** breaking change to the envelope or to any command's `data`
  shape. soda has no backward-compatibility shim — breaking is allowed, but the
  version must move so consumers can gate on it.
- When you bump it, update every lockstep consumer (§11) and the catalog (§9).

## 5. The three `data` shapes

`data` is **command-shaped**, not universally an array. Pick the optimal one of
exactly three sanctioned shapes:

| Shape | `data` form | Use for |
| --- | --- | --- |
| **List** | `T[]` | homogeneous rows (`files`, `changes`, `labels`, `chunks`, `conflicts`) |
| **Tree** | `{ <plural>: Node[] }` with child arrays on each node | parent→child data (`opened`, `status`, `log`, `filelog`) |
| **Object** | `{ ... }` | a single structured result (`materialize`, `doctor` summary) |

Examples in-tree:

- `opened` → `{ changelists: [ { cl, description, files: [ { path, rev, action, type, chunks? } ], blockedOperations: string[], reason?, markedAt? } ], conflicts: [ { path, cls } ] }`
- `status` → `{ summary: { ..., mainRepo: { root, name, repository, remoteUrl }, blockedSubmit: string[] }, files: [ ... ], conflicts: [ { path, cls } ] }`
- `filelog` → `{ files: [ { path, revisions: [ { cl, date, description } ] } ] }`
- `filelog -l` → `{ file: { path, startCl, range: { start, end }, revisions: [ { cl, parents, date, description, diff } ] } }`; `diff` is an opaque focused unified patch and can be empty for a merge commit.
- `log` → `{ streams: [ { name, current, ahead, remote?, remoteBranch?, commits: [ { sha, subject } ] } ] }`
- `submit` / `submit [files...]` → `[{ submittedChange, commit, subject, parents, committedPaths, caseOnlyMoves?, remainingOpened, push? }]`. For scoped case-only moves, `caseOnlyMoves` lists `{ before, after }` with exact spelling from the parent and committed trees. `committedPaths` uses workspace path identity and can fold case on Windows. `remainingOpened` lists only committed paths that remain open in any changelist, not unrelated pending files. `push` is the `PushResult` on success with `-p`.
- If publication fails after a local commit, `submit -p` exits with code 1 and returns `ok: false` with the local receipt in `detail.submit`. This includes a guarded refusal for remaining open paths. The receipt does not prove the remote state. Check `sd push -n` before retrying. Do not submit the same work again.
- `push` and `push -n` report `data[0].pushEndpoint` for display and `data[0].pushEndpointId` for `-E`. A successful `submit -p` includes both fields in `data[0].push`. Preview reads the live push destination without updating tracking refs or `FETCH_HEAD`. It omits `remoteTip` for an absent branch. Multiple distinct push destinations are rejected.
- `history -u` → `{ head, base: oid|null, remote, remoteBranch, pushEndpoint: string|null, pushEndpointId: hex|null, fullHistory: true, commits: [{ commit, parents, subject, files: [{ path, oldPath?, status, blobOid, sha256, crlfSha256? }] }] }`. Live history uses the same destination and ID as push preview. `pushEndpoint` is null with `-r` or without a configured remote in local mode. `pushEndpointId` is null with either `-r` or `-l`. `status` is `added|modified|deleted|renamed|copied|typechange`; `blobOid` and `sha256` may be null, and `crlfSha256` is optional. Renames include `oldPath` and match either name. Hashes describe the destination `path`.
- `pushEndpointId` is an opaque 64-digit hexadecimal identifier for the Git push address after URL rewrites and before server redirects. It excludes URL credentials. Pass it unchanged to `push -E` or `submit -p -E`. It is null if the URL contains a query or fragment, if an SSH path depends on the account's home directory, or if Soda cannot identify the address. A null ID cannot guard a write. Never use the display string as an ID.
- `history -u -x` → same object with `base: null`. Only commits unreachable from all advertised branch heads at the push destination are included. Plain `-u` includes all local history for a missing branch.
- `history -u -t` adds `destinationExists` to the live result. If `true`, `base` is the destination tip and the range is `base..head`. If `false`, `base` is null and the range is the same as `-u -x`. A failed inspection is an error, not an absent branch.
- `files -s` → `[{ path, tracked, ignored, opened, changelist, remoteExists, matchesRemoteTip }]`. Supply paths, selectors, or `-T`. Both comparison fields are null without `-r`, `-u`, or `-p` and false for an absent file or tip. `remoteExists` is true if the comparison tree contains the file, even when the local file is missing or differs. `matchesRemoteTip` compares content. `-u` remains fetch-oriented and returns the original array shape.
- `files -s -p` returns `{ files, head, remote, remoteBranch, remoteTip, ahead, behind, pushEndpoint, pushEndpointId }` without updating tracking refs. Each file adds `owners`, the list of pending changelists for the path. An unopened path has `[]`. An implicit edit has `["default"]`. A shared file can list multiple owners even though `changelist` shows only one. If the branch is absent, `remoteTip` is null, `ahead` counts all local commits, and `behind` is zero.
- `shelf show` → `[ { id, sourceCl, path, action, oldPath?, type, inferred } ]`. A rename is one record with `action: "move"` and `oldPath`.
- `continue` → `[ { commit, parents, status, stream, published?, next? } ]`. `continue` never publishes. After a `sd sync` conflict, `published` is false and `next` names the push that is still missing. `submit` returns the same two fields when it finishes that merge without `-p`.
- `abort` → `[ { status: "aborted", target, restored } ]`. If the conflict records cannot be read, the result is `[ { status: "aborted", reason, backup, restored, check } ]`: `backup` is the folder with the saved records and files, and `check` lists changed files that abort left alone.
- `shelf restore` → `[ { action: "restored", id, sourceCl, targetCl, inferred, kept, conflicts, files: [ ... ], cleanupPending?, cleanupError? } ]`. When the restored files, conflicts, and pending changelist commit cleanly but post-commit shelf removal fails, the command still succeeds (exit 0) and sets `cleanupPending: true` with `cleanupError` so callers know the restore committed while shelf cleanup remains pending.
- `doctor -w <directory>` → one record for each repository: `{ recordType: "repository", name: "repository", ok, detail, action, path, findings }`. `findings` holds the records that `doctor` gives for that repository. A directory that cannot be read gives a `folder-search` issue. The exit code is 1 if a record has `ok: false`.
- `doctor` → a `damaged-state` record tells about a state file or a Git file that cannot be used. `issueKind` names the file type and `path` names the file. After `sd doctor fix`, `detail` tells what was restored and what was lost, and `backup` names the folder with the replaced files.
- `doctor` → flat records `{ name, ok, detail, issueKind?, path?, action?, fixStatus? }`, one per check finding. Worktree-ledger records use `name: "worktree-ledger"` and `issueKind: "orphaned-worktree-ledger"`; `fixStatus` is `removed` when `sd doctor fix` reclaimed the ledger, `retained` when pending changelist files require manual inspection, and `failed` when cleanup could not complete. A `phantom-dirty` record (`{ issueKind: "phantom-dirty", path, fixStatus: "restored" }`) marks a working-tree file git flagged modified but byte-identical to HEAD after filters; `sd doctor fix` refreshes its index stat data without rewriting file bytes and reports `fixStatus: "restored"` only after a fresh repository read confirms clean status. A failed refresh emits an issue record instead. A `registered-temp-residue` record carries the exact residue path in `path`; plain `sd doctor` reports it without mutation, while `sd doctor fix` removes only registry-owned residue and reports `fixStatus: "removed"` or `fixStatus: "failed"`. A `case-collision` record (`{ issueKind: "case-collision", path, hint }`) marks a case-only path collision in the git index that a case-insensitive filesystem cannot materialize; `sd doctor` reports it read-only even under `fix`, because resolving it rewrites HEAD, and the record's `path` is the git-dirty variant with a hint to run `sd revert <path> -f`. A `sidecar-opened` record (`{ issueKind: "sidecar-opened", path: ".sd", action, fixStatus }`) counts pending records whose workspace path is inside the repository soda workspace. Plain `sd doctor` reports the count without mutation. `sd doctor fix` drops only those pending entries and their chunk assignments, leaves ordinary user pending records in place, and does not delete workspace files. A clean scan emits no `sidecar-opened` record. Git worktree registrations with missing checkouts appear as `git-worktrees` records with `issueKind: "prunable-git-worktree"` and `path` pointing to the `.git/worktrees/<name>` admin directory; plain `sd doctor` reports them read-only without mutation, `sd doctor fix` prunes non-sidequest prunable registrations with `fixStatus: "removed"` or `fixStatus: "failed"`. A registration of a Soda sidequest without a folder appears as a `damaged-state` record with `issueKind: "sidequest-worktree"`.

- `doctor` → `stale-chunk-assignment` reports the file path, changed line ranges, and their former named changelists. `sd doctor fix` releases only the stale assignments to `default` and returns `fixStatus: "released"`. It does not change working files or valid chunk assignments.

`vdiff` is a flat `ResultSet`. On Windows, live mode returns after the detached
native worker reports readiness. Its record contains `window: "native"`,
`sessionId`, `generation`, `source: "live"`, `viewerPid`, and `logPath`.
Captured and DPK launches use `source: "captured"`; `-w` returns source
metadata without opening a viewer. The native receipt has no browser URL or
session path. Static `-o` export is unsupported.

A flat `ResultSet` (one record per row) renders to the **List** shape and is the
right tool for genuinely flat lists. A `StructuredResult` carries the **Tree**
or **Object** shape. Build flat commands with `ResultSet`; build hierarchical or
single-object commands with `StructuredResult` (`src/domain/StructuredResult.ts`).

Status and prompt consumers should treat the `status` payload as stream-first. The
current stream identity is the primary location, `default` is the reserved base
stream, and the branch field is the backing implementation detail for that
stream. Prompt integrations and shell prompts should read the status summary's
stream/prompt identity instead of assuming a no-stream or branch-only state.

The branch is still worth showing when it contradicts that identity. Compare
`branch` against the stream name and against `defaultBranch`: when it matches
either, the stream name already says everything, and when it matches neither,
the pairing is real state and the branch belongs in the prompt. `defaultBranch`
is captured the first time a worktree leaves the default stream, so consumers
fall back to `main` when it is absent. A plain git repo reports `initialized:
false` with the reserved `default` stream, so consumers show its branch rather
than the literal word `default`.

`status.summary.repoRoot` is always the inspected worktree root. In a sidequest,
that is the sidequest worktree. Consumers that need the owning main repository
should read `status.summary.mainRepo`, which contains `root`, `name`,
`repository`, and `remoteUrl`. `mainRepo.repository` and `mainRepo.remoteUrl` are
`null` when no origin remote is configured, while `mainRepo.name` falls back to
the owning root basename.

### `data.hooks[]` — repo lifecycle hook results

Commands that can run a repo lifecycle hook at their verb boundary report the
outcome on `data.hooks`, an array of entries shaped:

| Field | Type | Meaning |
| --- | --- | --- |
| `hook` | `string` | Hook name, `post-merge` or `post-checkout`. |
| `ran` | `boolean` | Whether the hook process was launched. |
| `exitCode` | `number` | The hook's exit code. `0` when it was not launched. |
| `durationMs` | `number` | Wall time of the hook process. `0` when it was not launched. |
| `outputPreview` | `string` | Captured stdout and stderr, joined and trimmed. |
| `skipped` | `"flag" \| "preview" \| "missing" \| "config"` | Present only when `ran` is `false`. |

The argument vector contract is parity with Git: `sd` invokes `post-merge` with one argument, the squash flag `"0"`, and `post-checkout` with three arguments, the previous HEAD sha, the new HEAD sha, and `"1"` for a branch checkout, so a hook body that forwards `"$@"` behaves the same as it would under Git.

`sd pull` and `sd sync` report `post-merge`; `sd stream create <name>`,
`sd stream switch <name>`, and deletion of the current named stream report
`post-checkout`. The array is empty when HEAD did not move, because the hook
belongs to a real worktree change and nothing ran. `skipped` distinguishes the
four reasons a hook did not run: `flag` for `-k`, `preview` for `-n`,
`config` for `lifecycleHooks.enabled=false`, and `missing` when the repo has no
such hook.

Hook stdout and stderr are captured into `outputPreview`, never inherited, so the
command still emits exactly one JSON document. A non-zero `exitCode` is reported
alongside a top-level `warning` and does **not** fail the command: the reconcile
or switch already succeeded before the hook ran.

## 6. Nest hierarchical data; keep render streams flat

**Nest when the data is a tree an agent consumes.** A flat `kind`-discriminated
stream repeats the parent key and a `kind` tag on every child row; nesting drops
both. For an agent measured in context tokens that is a real reduction, and the
consumer addresses children directly instead of scanning-and-grouping. Do **not**
emit a `kind`-discriminated flat stream as a command's default shape.

**Keep flat when the payload is a render stream, not an agent tree.** `sd diff`
and the merge bundle stay a flat record stream because their consumers are the
native `sd vdiff` viewer and the VS Code SCM — renderers that
walk a flat list, where the diff text dominates payload size and nesting buys
nothing. See [`DIFF.md`](./DIFF.md). This is a deliberate, documented exception,
not a license to flatten agent trees.

## 7. Field naming and losslessness

- **Plural arrays are named for their element:** `files`, `conflicts`, `commits`,
  `changelists`, `paths`, `cls`.
- **Never let a field's type vary by cardinality.** A value that can repeat is
  **always** an explicit array, even with one element. The old tag-coalescing
  habit produced `cl: string | string[]` and `path: string | string[]`, so a
  consumer could not know cardinality from the key. Banned. Emit `cls: string[]`
  / `paths: string[]`.
- **`StructuredResult` is required for array-valued fields.** The flat
  `ResultField` model only holds scalars, so any record needing an array field
  (e.g. `conflicts` with `cls[]`, `apply`/`pack`/`undo` with `paths[]`) must use
  `StructuredResult`, not repeated tags.
- Additive block metadata is allowed on tree-shaped payloads: `opened`
  changelist records may carry `blockedOperations`, `reason`, and `markedAt`,
  and `status.summary` may add `blockedSubmit` without removing or reshaping
  existing fields.
- Refusal records must carry their cause in structured fields on the command
  record itself. Use a stable `reason` plus the concrete comparison inputs that
  made the command refuse, such as the commit IDs in `mine` and `other`, merge base,
  ahead/behind counts, and binding names. The journal only preserves command
  output preview as forensic evidence, so do not rely on hidden text or runtime
  journal code to recover omitted cause data later.
- Derive, don't duplicate: drop redundant counters an agent can compute
  (`files.length` replaced the old `fileCount`).

## 8. Adding a new command — output checklist

1. Decide the shape (§5). Flat list → `ResultSet`. Tree/object → `StructuredResult`.
2. Return it from your `runCommand`/`runMutatingCommand` body. Never hand-write
   an envelope; never `JSON.stringify` your own `{ ok... }`.
3. If you must emit from a non-`runCommand` path, use `successEnvelope` /
   `formatRawError` (§2). Do not add a 7th bespoke emit site.
4. Use explicit arrays for repeatable fields (§7).
5. Add or update the command's schema and flags in the Rust catalogs (§9).
6. Add an exact-stdout golden scenario and any needed normalizer scrub (§10).
7. If the shape is breaking, bump `SCHEMA_VERSION` and update consumers (§11).

## 9. The `sd schema` catalog must tell the truth

The Rust command-contract and schema catalogs are the machine-readable source
for `sd schema`. They are a
contract agents trust, so it must match reality:

- `output.schema` for each command must describe the **real** shape: object vs
  array container and the top-level field names (e.g.
  `"{ streams: { name, current, ahead, commits: { sha, subject }[] }[] }"`), not
  a stale free-text type name.
- `envelope.successEnvelope` / `errorEnvelope` must list the **exact** keys the
  formatter emits — no phantom fields. The catalog also declares any optional
  success-envelope keys separately in `envelope.optionalSuccessEnvelope`, so the
  strict key-equality guard compares a real envelope against the frozen base
  success-envelope list plus the explicit optional list.
- Bump the catalog `schemaVersion` with the wire contract (§4).

These are enforced by tests (§10); a drift is caught, not discovered later.

## 10. Testing obligations

Output is contract; it is tested as contract.

- **Frozen CLI reference.** `tests/fixtures/cli-reference.json` preserves
  frozen CLI contract responses. Native arity, global, help, inventory, and
  schema tests compare them through `tests/support/cli_contract.rs`. Reviewed
  native wording changes live in a separate overrides fixture. Refresh only
  through a reviewed `cargo xtask capture-cli-reference` invocation. See the
  fixture README.
- **Envelope and shape parity.** Native contract tests check declared keys,
  output containers, and real arrays.
- **Universal fields.** Native envelope tests check `schemaVersion` and
  `timingMs`. `cargo xtask ci` runs these tests.

## 11. Consumers move in lockstep

A breaking output change is only safe if its consumers change with it in the
same commit. Known in-repo consumers:

| Consumer | Reads | On a shape change |
| --- | --- | --- |
| `extensions/oh-my-posh/sd-status.ps1` | `sd status` (`data.summary` stream, branch, defaultBranch, initialized) | update the field path |
| `extensions/vscode/src/sodaCore.ts` | `sd status`, `sd chunks`, `sd schema -s`, `sd materialize`; pins `schemaVersion` | update the extension contract helper and rerun the VS Code tests and typecheck |
| `windows` native viewer | the `sd diff` / merge bundle | keep the bundle flat (§6) |

The VS Code extension owns its hand-maintained JSON contract helper in
`extensions/vscode/src/sodaCore.ts`. The VS Code binding in
`extensions/vscode/src/extension.ts` owns VS Code UI wiring and imports that
helper.

The extension can be validated without launching VS Code. Its JavaScript tools
are isolated from core CI:

```text
cd extensions/vscode
npm ci
npm test
npm run compile
```

The extension tests verify that `src/sodaCore.ts` matches the native CLI
`SCHEMA_VERSION` and that the extension package typechecks.

---

## TL;DR for a new command

Return a `ResultSet` (flat list) or `StructuredResult` (tree/object) from your
`runCommand` body. Never write your own envelope. Use explicit plural arrays.
Update `registry.ts` `output.schema`. Add a golden. Bump `SCHEMA_VERSION` only
for breaking changes, and update the consumers when you do.
