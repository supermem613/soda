# Journal: local event journal and recovery evidence

In native workspaces, soda records local command and recovery activity in the
main repository's `.sd/journal`. Linked checkouts route to that shared main
workspace for both journal and report operations; resolving the route is
read-only and does not initialize or repair workspace state.
`sd journal` is the public inspection surface for that append-only event stream.
It resolves the shared `.sd/journal` and undo history through diagnostic
repository resolution, strictly read-only: it does not initialize workspace
state or repair the Git interlock, so broken interlock state does not prevent
journal inspection.
The journal is local-only and never transmitted or collected. Treat it like any
other local developer data.

Journal context records the actual worktree and compiled soda version, together
with the repository's actual HEAD and ref context. Git discovery or configuration
errors are explicit errors, never a fallback to treating the directory as a
non-Git workspace.

`sd history` is the public history surface: the stream-first view of submitted
work and current workspace state. `sd journal` is the lower-level view on the raw
event timeline. Undo and redo target explicitly identified journal events; they do
not fall back to an implicit "last event" or stack pointer.
An event is not necessarily eligible for undo: do not promise supported undo
without a corresponding recovery snapshot.

## Diagnostic report bundles

When an `sd` command fails or behaves unexpectedly, package local diagnostic evidence from the journal into a timestamped temp zip with `sd report create`. The command returns the zip path and includes the latest failed command when one is available. Then run `sd report inspect <zip>` to summarize the archive as JSON for processing. Keep the journal local-only privacy boundary intact.

## What lives in the journal

Each captured command writes a begin and end record. The journal stores:

- `sd sidequest` commands, with `JournalCapturePolicy::Capture` applied to both
  succeeded and failed sidequest operations
- command name and argv
- cwd, worktree, stream, sidequest, and event ID
- timestamps, exit status, and a capped preview of stdout/stderr
- recovery metadata for snapshot-backed undo/redo
- `lifecycleHooks`, the repo lifecycle hooks `sd` ran at the command's verb
  boundary, each with its `hook` name, whether it `ran`, its `exitCode`, its
  `durationMs`, and a `skipped` reason when it did not run. Native Rust
  records may also include the hook protocol version, executor identity and
  version, hook content digest, invocation ID, phase, completion state,
  captured output, warning, and error fields.

`lifecycleHooks` is a dedicated end-record field rather than something parsed
back out of the stdout preview. The preview is capped, so it cannot be relied on
to prove what ran; without a structured field the journal could not answer
whether a repo's `post-merge` hook fired after a `sd sync`, or why it did not.

Initialized Rust workspace commands persist one begin/end pair at the public
`render_at` boundary. The end record includes lifecycle and guard hook metadata,
including failed hook outcomes, in `lifecycleHooks`. Pairing is exact once per
captured command. Journal append failures are forensic-only and never replace
the command output, exit code, or original error.

When a journal append fails, a JSON-object command result may include an
optional top-level `journalWriteErrors` array. For non-object output, soda emits
the append diagnostic explicitly on stderr. The library result carries these
supplemental diagnostics separately from stdout and the command exit status; the
executable emits them on stderr at its IO boundary. Either path retains the
original command result and exit status.

`sd journal <event-id>` derives event detail from the command's JSON output
preview. If a command refuses to act, the command record should emit structured
cause fields such as a stable `reason`, the commit IDs in `mine` and `other`, and the
comparison inputs that drove the refusal. Add those fields at the command output
site so the journal captures the same forensic evidence automatically.

When a reconcile unions incoming-only files into the workspace, the record also
carries an `integratedPath` detail for each such file. Each `integratedPath`
names an incoming-only change that the union brought in, so the journal shows
exactly which paths a clean convergence integrated rather than leaving them
opened for a later step.

Inspection surfaces such as `sd tdiff` and `sd vdiff` are still journaled. The
terminal review records its deterministic text preview; the visual review
records the native `window`, `sessionId`, `generation`, `source`, `viewerPid`,
and `logPath` details.
They are recorded as non-undoable events so `sd journal undoable` cannot offer a
visual inspection as a recovery target.

A journal event is the authoritative event ID used for strict undo/redo. The
event ID is stable and unambiguous for a captured operation; undo/redo must name
the event exactly.

## Undo/redo coverage

Native undo and redo behavior is tested by the Rust suite. `submit`, `assign`,
`stream`, `shelf`, `change`, `revert`, `reword`, `chunk`, and `rewind` restore
and re-apply their own working-tree or changelist bytes across undo and redo
cycles. `rewind` rewrites tracked bytes without moving
HEAD, so its capture also records the pre-command bytes it overwrites and rebuilds
the pre-command snapshot from the settled workspace, letting undo restore the
earlier revision along with any unrelated pending edits and redo re-apply the
rewound one. `read-preserves-redo` commands, including `sd tdiff` and `sd vdiff`, run without
disturbing redo history. Commands in that category that can never change
workspace state are listed in `src/journal/readOnlyCommands.ts` and skip undo
capture entirely, so they write no snapshot at all. Membership there requires
that the command run through `runReadCommand`, which keeps `buildContext` from
reconciling or persisting auto-discovery, and that its own body write nothing for
any argument or flag it accepts. Each `explicit-exception` entry must declare a typed
`workflow` drawn from the closed allowlist in
`src/journal/undoRedoExemptionWorkflows.ts`, and that workflow must list the
command. The human-readable reason is documentation only, so a local mutation
cannot self-exempt by wording its reason to match a keyword.

`sd unsubmit` writes a versioned transaction and a recovery ref before it moves the
active ref, and `sd unsubmit` finishes that transaction after a stop. It saves the
state for undo before the first change, so a repeated run never saves an incomplete
history rewrite. When it finishes, it enters the undo stack:

- `sd undo <event-id>` puts the removed commits back.
- `sd redo <event-id>` removes them again. It first repeats the check for published
  commits. For `-a` it also fetches the upstream branch first.
- The saved state protects the old tip, so the recovery ref is deleted. The
  `recoveryRef` in the output names the `refs/sd/ops` ref of the saved state. The
  old tip stays available as long as the undo history keeps the operation.

`sd undo` of a submit follows the same rule. It refuses when a remote branch contains
a commit that it would remove. Submit a new change that reverses it instead.

A transaction that an older sd started finishes without undo and keeps its recovery
ref. `sd undo` remains strict LIFO.

### Unsubmit transaction compatibility

Unsubmit recovery records have two compatible versions:

- **v1** records plain `sd unsubmit` for the current unpublished single-parent
  tip.
- **v2** records `sd unsubmit -a` for an unpublished range. It refreshes the
  authoritative upstream, derives its merge base with HEAD, supports
  merge-containing ranges, proves every removed commit is unpublished, and
  preserves the aggregate base-to-tip tree delta.

On a named stream, both versions record the stream name and target
`refs/sd/streams/<name>`. Resume then also moves the detached HEAD and the
stream tip in `streams.json`. For `-a`, the base comes from the bound remote
branch, or from the local default branch when the stream has no binding.

The v2 transaction accepts no positional base or long alias. Its dry-run form is
exactly `sd unsubmit -a -n`; `-n` requires `-a`. The transaction's
`changelist` is nullable only when the expected aggregate delta is empty. A
non-empty expected delta records a changelist, while an empty delta creates no
changelist.

If recovery scan reports an incomplete v1 or v2 transaction, resume it with
`sd unsubmit`. The resume command is the same public command for both
transaction versions.

Unsubmit preview records are read-only evidence. A `previewBlockers` field
identifies preconditions that still prevent the history rewrite; an otherwise
successful preview does not prove that mutation is ready. Index-only staged
data is preserved by preview, and the journal must not describe preview as
clearing or recovering it. Actual mutating commands save an exact index
backup and unstage it without changing worktree bytes during cleanup. Recovery
validates the original index before it is cleared, so normalization cannot
hide index drift from its checks. Sidequest recovery,
refresh and unsubmit still validate their remaining preconditions.

### Submit snapshots

- Submit state hashes capture durable workspace state without pending worktree bytes.
- Context settle may legitimately change the hash after auto-discovery because it
  represents settled pre-command state.
- Successful submit after snapshots carry a restore-only worktree payload excluded
  from `stateHash`.
- Undo overlays that payload after `resetHard`.
- Drift redo continues to use the stash.
- An omitted recorder command retains full capture; production submit callers pass
  `submit` explicitly.

### Undo storage

Each saved state is one file in `.sd/journal/undo/snapshots`:
`<event-id>-before`, `<event-id>-after`, and `<event-id>-current` for
unsaved work that an undo set aside.

- Content that a commit already holds is stored as its Git blob id. Other content
  is stored as exact bytes in the file.
- The `after` file stores only the difference from its `before` file.
- `refs/sd/ops/<file name>` keeps the commit that a saved state returns to
  reachable, so Git garbage collection cannot remove it. The `before` and `after`
  files of one operation share a ref when one commit protects both. The ref is
  removed together with the file.
- Every read checks the content hash. Undo and redo check all saved data before
  they change a file or a ref.

`history.json` is the list of operations. A command replaces it in one atomic write
and then deletes the files that no operation uses. A file that cannot be deleted
does not fail the command. `sd doctor fix` removes it later.

### Stopped undo or redo

Undo and redo change many files, so a stop can leave a mixed state. All checks
run before the first change. Then sd writes `restore-transaction.json`, and it
removes that file when the history is written.

While the file exists:

- Every command that changes the workspace refuses and shows the exact
  `sd undo <event-id>` or `sd redo <event-id>` to run.
- `sd doctor` and `sd recovery scan` report the same command.
- That command sets the current files aside in the `stashes` of `history.json`
  and then does the whole restore again.

Files that sd no longer tracks but that must stay in place are copied to
`restore-kept` first, so a stop cannot lose them.

### Work that was set aside

When undo or redo finds newer changes, it sets them aside first. The matching redo
or undo brings them back. A new command after the undo ends that redo step, and a
finished stopped restore also leaves its set-aside files. `sd recovery scan` lists
such work in `setAside`:

- `sd recovery shelve <event-id>` turns the work into a shelf. It changes no file
  in the workspace.
- `sd shelf show` and `sd shelf restore` then show and apply it.

Undo keeps at most `journal.undo.maxEntries` of these entries. A shelf stays until
you delete it.

### Undo format upgrade

The `version` in `.sd/meta.json` is `2` for this format. In a repository with
version `1`, commands stop with `"reason":"repo-upgrade-required"` and change
nothing. `doctor`, `help`, `schema`, `report`, and `update` still work.

`sd doctor fix` upgrades the repository. To upgrade every repository below a
directory, use `sd doctor fix -w <directory>`. The upgrade does these steps:

1. It finishes an interrupted undo or redo.
2. It converts every saved state and compares each byte with the original.
3. It replaces the old folder and writes version `2`.
4. It deletes the old data last, so a stopped upgrade can run again.

If an old saved state is damaged, the upgrade removes that operation and all
older ones from undo and reports each one. It keeps their files in
`.sd/journal/undo/unreadable`. An older sd cannot use the repository after the
upgrade.

`sd doctor` emits an `undo-storage` record when a saved state cannot be read or
when its Git ref is lost or unused. `sd doctor fix` restores the refs. It moves
the files of unreadable operations to `.sd/journal/undo/unreadable`.

## Recovery model

The journal is forensic evidence, not the only backup. Explicit recovery
artifacts (packs, recovery exports, shelves, carried conflicts, unsubmit recovery
refs and transactions, and other durable workspace state) remain the
authoritative state that can be restored. Journal records help you discover the
right recovery artifact and the event that produced it. `sd recovery scan`
reports incomplete unsubmit records with `sd unsubmit` as the exact resume
command, and a stopped undo or redo with the command that finishes it.

`sd recovery scan` includes registered sidequests for the current repository
identity. It reads each Soda stream ref from the registered origin repository
and reports missing child worktrees and missing stream refs. A missing stream
ref takes precedence when both are missing. The total count includes sidequests
and the other recovery artifact categories.

`sd recovery export -o <file>` includes the global registry entries recorded for
the shared origin repository root, with workspace state and pending worktree
payloads. `sd recovery import -i <file>` restores those payloads and merges the
supported registry index by key without removing unrelated entries. It maps each
imported `repoRoot` to the current shared origin root but retains the recorded
repository identity, child path, and metadata. It does not create or move child
worktrees. The result reports the actual number of imported sidequest entries.
Import does not promise rollback of payloads already written if a later step
fails.

## Config

Journal retention is controlled by `journal.*` settings:

- `journal.ringMaxBytes`: total retained bytes. Default: `16777216` (16 MiB).
- `journal.segmentMaxBytes`: per-segment size before rotation.
- `journal.outputPreviewCapBytes`: maximum stored output preview.
- `journal.undo.maxEntries`: maximum retained undo operations. Default: `25`.
- `journal.undo.maxBytes`: maximum measured undo snapshot bytes. Default:
  `134217728` (128 MiB).
- `journal.undo.minEntries`: minimum newest undo operations preserved. Default:
  `10`.

Undo retention is count and byte based, with no age limit. Whenever an
operation enters the undo stack through capture or redo, soda evicts the oldest
operations first while preserving at least `journal.undo.minEntries`. History
is published before an evicted operation's snapshot pair is deleted, so an
interrupted cleanup can leave reclaimable residue but cannot leave history
pointing at a deleted snapshot.

`sd doctor` emits an `undo-hygiene` record only when it finds grace-expired
unreachable snapshots or stale undo history temp files to reclaim; the
record also carries the counts of pending in-grace objects. A clean scan with
nothing to reclaim emits no record at all. The scan reports counts only and never
walks snapshot trees to produce an upfront reclaimable-byte total. `sd doctor fix` revalidates under the shared undo writer and reclamation lease, then
removes every grace-expired unreachable object in a single uncapped pass,
tallying freed bytes as `reclaimedBytes` while it deletes. It emits a record only
when it reclaims something or the writer lease is busy. Reachable snapshots and
in-grace objects are preserved. If the lease is busy, the fix fails closed and
removes nothing.

Undo snapshots exclude the repository soda workspace (`.sd`) from pending
worktree payloads. That filter prevents recursive capture of soda-owned state.
It does not rewrite or delete reachable historical snapshots. Existing pending
records whose workspace path is inside `.sd` are a doctor repair, not an undo
rewrite: `sd doctor` reports them as `sidecar-opened`, and `sd doctor fix` drops
those pending entries without deleting soda metadata or snapshot trees. Do not
delete `.sd` to recover from that damage.

Undo behavior is checked by the native journal tests under `cargo xtask ci`.
The historical TypeScript undo-measure script is not a tool in this workspace.

## Public commands

- `sd history` — stream-first history view.
- `sd journal` — inspect the local journal and query events.
- `sd undo <event-id>` / `sd redo <event-id>` — replay snapshot-backed recovery
  by exact event ID. Both take `-n` to preview without restoring.

### Undoing across a dirtied workspace

Undo requires its target to be the top of the undo stack, and that rule is
absolute: an event buried under a newer one is refused.

It does not require a clean workspace. Cleaning by hand could never work, because
every command that cleans the tree is itself recorded and takes the top of the
stack, putting the intended target further out of reach. So `sd undo` captures
whatever the workspace has drifted to, restores its target, and reports what it
set aside. `sd redo` then restores that drift along with the operation's own
state, which makes the two an exact round trip.

The captured drift lives in a `<event-id>-current` snapshot beside the
operation's `-before` and `-after` pair. Recording any new operation invalidates
the redo entry, but the drift is uncommitted user work rather than history, so it
moves to a retained list instead of being reclaimed with the entry. That list is
bounded by `journal.undo.maxEntries`, and the hygiene sweep treats everything on
it as reachable.
