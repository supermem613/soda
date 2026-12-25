# Changelists, chunks, and commits

Soda tracks multiple named, stackable pending changelists (CLs) over one working
tree. **Chunks** (maximal runs of contiguous changed lines) are the minimum unit
of ownership, so one dirty file can have chunks in several changelists at once.

Edits, additions, and deletions auto-track into the `default` changelist; there
is no staging step.

## Path-selector families

Multi-file selectors resolve relative to `cwd` and use one consistent syntax across all file-set commands:

| Selector | Scope | Example |
| --- | --- | --- |
| `dir/...` or `./dir/...` | **Recursive** — all matching files under `dir/` including subdirectories | `sd assign -c feat ./src/...` |
| `dir/*` or `./dir/*` | **Single directory** — direct children of `dir/` only (does not descend into subdirs) | `sd assign -c feat ./src/*` |
| `.` or `...` | Recursive under `cwd` | `sd revert .` |
| `*.ext`, `?`, `dir/.../*.rs` | `*` stays inside one directory segment; `?` matches one character; `.../` matches 0+ dirs | `sd diff ./src/*.rs` |
| `dir` or `dir/` (bare dir) | Rejected by `assign`/`diff`/`chunks`/`revert` (use `dir/...` or `dir/*`); recursive in `opened` and tracked commands | `sd opened src/` |

Path arguments belong to three command-specific families:

- **Opened-file selectors** (`sd assign`, `sd diff`, `sd chunks`, `sd revert`):
  resolve `.`, `...`, `dir/...`, `dir/*`, `*`, and `?` against opened files under `cwd`; reject bare directories. `sd opened [path]` accepts both selectors and bare directories (`src/`, `src/...`, `src/*`).
- **Tracked-file selectors** (`sd files`, `sd print`, `sd filelog`, `sd remove`, `sd rewind`):
  resolve the same selectors (plus bare directories) against tracked Git files.
- **Single-file paths** (`sd chunk`, `sd resolve`, `sd materialize`, `sd annotate`):
  require one concrete repository file and reject multi-file selectors.

## Inspecting pending work

```text
sd status              # full snapshot: stream, branch, bind, CLs, opened files, sidequests, conflicts
sd status -s           # fast summary only (skips per-file arrays and sidequest registry read)
sd opened              # opened files grouped by pending CL
sd opened -c <cl>      # filter to one CL
sd opened -a           # list all CLs (including empty ones)
sd opened <path>       # scope to a directory (src/), literal file, or selector (src/..., src/*, .)
sd chunks [file]       # per-chunk CL ownership (file or selector: ., src/..., src/*)
```

Read-only inspection commands never mutate workspace state. `sd status` and
`sd opened` preserve original path casing on Windows (no lowercase folding) and
emit `oldPath` for auto-detected moves alongside the destination `path`.

## Managing named changelists (`sd change`)

```text
sd change <cl>                     # create a named pending CL
sd change delete <cl>              # delete a named pending CL
sd change -b <cl> [-d "<reason>"]  # block (protect) a pending CL from submit
sd change -a <cl>                  # allow (remove submit protection from) a pending CL
```

## Moving and renaming files (`sd move`)

Move or rename files or directories across disk and Soda pending state:

```text
sd move old.txt new.txt                  # rename file and track move in pending state
sd move docs/guide.md docs/GUIDE.md      # case-only rename (safe on Windows/macOS, 0 caseCollisions)
sd move -c feat a.rs b.rs src/           # move multiple files into a directory and assign to CL
sd move -n old-dir new-dir               # preview planned moves without mutating disk or state
sd move -f old.txt existing.txt          # overwrite an existing destination file
```

Changelist assignment and per-chunk ownership follow moved files automatically
(unless `-c <cl>` reassigns them), multiple sources require `<destination>` to
be an existing directory, and case-only renames on case-insensitive filesystems
use a two-step rename and reconcile files already renamed on disk. Each move
records an undoable journal `eventId`, and `sd undo`, `sd redo`, and `sd revert`
restore the original path and casing.

## Removing and untracking files (`sd remove`)

Remove clean tracked files from disk and tracking, or stop tracking ignored files while keeping local bytes:

```text
sd remove file.txt                       # delete clean tracked file and open pending delete
sd remove -n dir/                        # preview recursive tracked removals without writes
sd remove -k dir/                        # untrack ignored files while preserving local bytes
sd remove -k -c untrack Scratchpad/...   # assign keep-local deletes to a named pending CL
```

- Plain mode refuses dirty, staged, non-regular, or shared files and never deletes untracked bytes.
- `-k` preserves local bytes, requires an active ignore rule (rechecked at `sd submit`), stages no Git change, and stays reversible via `sd revert`, `sd undo`, and `sd redo`.
- Keep-local pending entries cannot be packed into `.dpk` archives or saved to shelves.

## Assigning files and chunks (`sd assign`, `sd chunk`)

Move whole opened files into a named CL (concrete paths or selectors; batched in one scan and one `pending.json` write):

```text
sd assign -c <cl> [-d "<description>"] <files...>
sd assign -c <cl> ./src/...                 # recursive: all opened files under src/ (including subdirs)
sd assign -c <cl> ./src/*                   # single directory: direct opened children of src/ only
sd assign -c <cl> .                         # recursive under cwd
sd assign -c <cl> -f <file|-> [-0]         # literal batch paths; -0 reads NUL separators
sd assign -c <cl> -o -i <files...>          # default-CL ownership only; ignore unmatched unopened files
```

Bare directories (`sd assign -c <cl> src`) are rejected with a `src/...` hint.
`sd assign` preserves original path casing on Windows. When assigning the
destination of an auto-detected move, it also co-assigns the paired source
deletion if that source is still unowned (`default`), without stealing a source
already owned by another named CL.

Assign changed line ranges of a shared file without absorbing other slices:

```text
sd chunks src/app.rs                        # read worktree line ranges and current owners
sd chunk -c <cl> src/app.rs:10-25           # move lines 10..25 to <cl>
sd chunk -d src/app.rs:10-25                # unassign lines 10..25 back to default
```

Other changelists keep their chunks when you submit one changelist of a shared
file. If you edit a chunk after you assign it, `sd opened` names the lines in
`diagnostics`, and `sd submit` and `sd pack` refuse for the old changelist and
for `default`. Run `sd chunk -c` to assign the lines again, or `sd chunk -d` to
release them.

## Stacked changes and freezing verified work

Never leave work in `default`. Keep each task, turn, new request, or unrelated
fix isolated in its own named CL so it can be diffed, packed, reverted, or
submitted independently:

```text
sd assign -c step-1 src/a.rs
sd assign -c step-2 src/b.rs
sd revert -c step-2 -a             # drop only step-2
sd pack step-1 -o step-1.dpk       # snapshot only step-1
sd submit -c step-1 -d "Add step 1"
```

Freeze verified work before taking on follow-up work, replans, cleanup, or
speculative fixes:

1. If approved to commit, submit the verified slice first.
2. Otherwise move its files or chunks into a named CL (`sd assign` / `sd chunk`)
   or snapshot it with `sd pack <cl> -o <file>.dpk`.
3. Before sealing verification scope, run `sd chunks` and move default-owned
   shared-file hunks into their actual slices without changing file bytes. Never
   assign a whole shared file when that would absorb another slice.
4. Start new work in a separate CL instead of layering onto `default`.

## Submitting and rewording (`sd submit`, `sd reword`)

Do not submit a changelist while the repository has known failing tests. Fix or
explicitly isolate failures and rerun the smallest relevant test command first.

```text
sd submit -d "<description>"            # submit default CL as a Git commit
sd submit -c <cl> -d "<description>"    # submit one named CL without touching other CLs
sd submit [files...] [-c <cl>] [-d "<description>"] [-f <file|->] [-0] [-o] [-i]
                                        # scope the commit by paths; -f batch input, -0 NUL input
sd submit -p [-s <oid>] [-e <oid|none>] [-b <remote>/<branch>] [-E <id>] # commit, then push
sd reword -c <cl> -d "<description>"    # update a pending CL description
sd reword -d "<description>"            # rewrite current HEAD commit message
sd reword -d "<description>" <rev>      # rewrite commit message (current HEAD)
```

For reviewed default edits, run `sd submit -p -n -f <file|-> [-0]`. List both
names of a move with exact case. Check `data.files`, the raw `worktreeSha256`
and cleaned `sha256` values, the tree and the bound destination. Stop if
`approvalToken` is null. Named owners and incomplete moves prevent approval.
Use the same list with `sd submit -p -A <approvalToken> -f <file|-> [-0] -d "<description>"`.
On a mismatch, review a new preview. Never retry without `-A`.

`alreadyAbsent` skips an unowned path absent from HEAD and disk. It does
not prevent a token for other edits. Check `worktreeExists` and the raw
hash on regular no-op files. Read `code` on refused rows.
For the first commit only, add `-s none -e none` to **both** calls.
Require `headState: unborn` and `destinationExists: false`. Check that
the receipt has `parents: []` and only the approved `committedPaths`.

An actual `sd submit` returns `data[]` rows shaped as
`{ submittedChange, commit, subject, parents, committedPaths, caseOnlyMoves?, remainingOpened, push? }`.
Positional paths use opened-file selectors. `-f` reads literal paths.
For scoped case-only moves, read `caseOnlyMoves[].before` and `.after` for
exact parent and committed tree names. Do not infer case from `committedPaths`
on Windows. The same receipt is available in `detail.submit` if push fails.
`remainingOpened` includes only paths in `committedPaths` still open in any
changelist. Unrelated work does not block publication.

With `-p`, use `-s <oid>` for the exact pre-submit HEAD, `-e <oid|none>` for
the remote tip, `-b <remote>/<branch>` for the binding, and `-E <id>` for the
[inspected push destination](streams-and-sync.md#publishing-sd-push).
`-E` requires `-p`. A mismatch at preflight leaves the edit pending. `-s` checks the
single parent and selected paths and stops publication if any committed path remains
open. Complete active merges separately with `sd merge continue` and review the result.
On success `push` reports the result. On a post-commit push failure,
read `detail.submit` from the error. Verify the destination and tip with
`sd push -n`. Retry only the push with `-s <detail.submit.commit>` and the
reviewed destination guards. Do not repeat the submit.

`sd submit` and `sd reword` honor `commit.blocked` (see
[Config and diagnostics](config-and-diagnostics.md)).

## Taking back local submits (`sd unsubmit`)

Plain `sd unsubmit` reopens only the current unpublished single-parent tip:

- Moves the active attached branch or named stream to `HEAD`'s sole parent.
- Reopens the commit's add/edit/delete delta in one fresh pending CL
  (`data.changelist`).
- Requires a completely clean starting tree, refreshes an authoritative bound
  remote to prove the tip is local-only, and refuses root or merge commits.

Range mode `sd unsubmit -a [-n]` reopens the entire verified unpublished range:

```text
sd unsubmit -a -n    # read-only preview; inspect previewBlockers before mutating
sd unsubmit -a       # reopen aggregate base-to-tip delta into one pending CL
```

- Derives the merge base of `HEAD` and the freshly refreshed authoritative
  upstream, so it works even after upstream advances.
- Supports merge-containing unpublished ranges and proves every removed commit
  is unpublished.
- `-n` requires `-a`. A successful preview does not authorize mutation; inspect
  `previewBlockers`. If the blocker is index-only staged data, preserve it; do
  not claim recovery proceeds by clearing staged content.
- If the aggregate delta is empty, `data.changelist` is `null` and no CL is
  created.
- To discard the reopened work deliberately afterward: `sd revert -c <cl> -a`.
- If `sd recovery scan` reports an incomplete unsubmit transaction, inspect its
  recovery ref and run `sd unsubmit` again to resume.

## Reverting, rewinding, and cleaning (`sd revert`, `sd rewind`, `sd clean`)

### Discard pending edits (`sd revert`)

```text
sd revert <files...>          # restore opened files or selectors (./src/... recursive, ./src/* direct children, .)
sd revert -c <cl> <files...>  # scope revert to one CL
sd revert -a                  # revert all opened files across CLs
sd revert -c <cl> -a          # revert all opened files in one CL
```

Reverting a pending addition deletes the file from disk and removes its
ownership without creating a shelf archive. Pack or shelve additions you need to
keep before reverting them.

### Revert a submitted commit (`sd revert <change>`)

```text
sd revert <sha>        # open the inverse of a submitted commit in a new pending CL
sd revert -f <sha>     # force-resolve a case collision or forced single-commit revert
```

`-f` applies only when reverting a single submitted change (or resolving a case
collision by rewriting `HEAD` to drop the colliding index entry).

### Rewind tracked files or selectors without moving HEAD (`sd rewind`)

```text
sd rewind <path>@<rev>         # restore tracked file(s) from <rev>; HEAD stays put
sd rewind "./src/...@HEAD~1"   # recursive: all tracked files under src/ (including subdirs)
sd rewind "./src/*@HEAD~1"     # single directory: direct tracked children of src/ only
sd rewind -n <path>@<rev>      # preview without changing any files
sd rewind -f <path>@<rev>      # rewind even when matching files are already opened
```

Quote `"<path>@<rev>"` if the shell treats `@` specially.

### Clean untracked files and empty directories (`sd clean`)

```text
sd clean -n    # preview untracked files and empty directories that would be removed
sd clean       # write a recovery .dpk snapshot for files first, then remove untracked files and empty directories
sd clean -x    # also remove ignored files and empty directories
```

## Labels (`sd label`, `sd labels`)

Labels wrap Git tags:

```text
sd label <name>                 # create a lightweight label at HEAD
sd label -d "<msg>" <name>      # create an annotated label
sd label delete <name>          # delete a label
sd labels [pattern]             # list labels matching optional substring
```
