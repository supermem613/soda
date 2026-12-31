# soda DPK pack format

soda uses `.dpk` as a portable single-change package for checkpointing, shipping, and replaying one change outside the current branch. The format is a zip-based archive that carries a manifest and the content facets for each file change. This document describes the archive and manifest contract soda writes and reads.

## Native path alias handling

Windows workspace-path equivalence is separate from exact Git path spelling.
When packing pending files, soda resolves the canonical HEAD path and uses that
path for its base and changed facets. Ambiguous exact path keys in HEAD and in
the index are refused separately. Soda never omits a base facet to bypass an
alias error.

## Pending and submitted changes

`sd pack [change] -o <file.dpk>` first checks the pending changelist namespace.
A pending name such as `HEAD` takes precedence over a Git revision. With no
operand, a populated `default` changelist wins. Otherwise the sole populated
changelist is selected. Ambiguous selection reports the candidate names.
Pending packing retains the carried-conflict and recovery guards.

Other operands resolve to submitted commits, including `HEAD`, full commit
IDs, and unique abbreviations. A submitted commit must have exactly one parent
and a nonempty file delta. Root commits, merge commits, unknown revisions,
and empty changes are refused before archive publication.

Submitted facets contain exact parent-tree and selected-tree blob bytes,
independent of pending work and current worktree edits. Adds have base revision
0; edits and deletes have base revision 1. Binary deletes have no content facets.
The description comes from the selected commit. Provenance identifies the
current source workspace and HEAD, even when an older commit is selected.
Packing does not change source HEAD, refs, index, or pending work.

Submitted file type uses the portable DPK contract: a NUL in the first 8192
bytes means binary. Other bytes are text, including non-UTF-8 bytes and a NUL
outside that probe. Text facets remain raw bytes during packing and applying.
This archive rule does not change native workspace file classification.
Apply a submitted package in a clean recipient at the selected commit's parent.

## Unpushed branch changes

```text
sd pack -u -o C:\backups\work.dpk
sd pack -u -r origin/main -o C:\backups\offline.dpk
```

Use `-u` to export the current branch or Soda stream without pushing. By
default, Soda reads the live tip of the bound push destination. It does not
update tracking refs. If the branch has no binding, has never been pushed,
or you are offline, use `-r <rev>` to select a local comparison commit or ref.
For example, `origin/main` uses the local copy of that ref, which can be stale.
Soda does not contact a remote with `-r`. It never guesses a missing base.

The restore base is the unique common ancestor (merge base) of HEAD and
the comparison tip. If the two branches diverged, changes made only on the
other branch are not reversed in the pack. Unrelated or ambiguous histories
fail. The result reports `kind: "unpushed"`, `base`, `head`, `file`, `fileCount`,
`paths`, `readOnly` and `provenance`. The archive records the comparison as
`sourceOriginRef` and `sourceOriginHead`.

The pack contains the final changes from that base through all local commits,
all pending changelists and nonignored working files, including new files.
If you edit a committed file again, the working version wins. Fully reverted
changes disappear. Soda refuses conflicting staged and working versions and
pending keep-local removals instead of losing them. Do not combine `-u` with
a change, `-s`, `-p`, `-i` or `-v`. Use `-r` only with `-u` on this command.

Use a new output file in an existing directory outside all source worktrees
and Git metadata. Apply with `sd apply <file.dpk>` in a clean checkout of
the reported `base`, not necessarily the latest remote tip. This restores
pending changes, not the original commits or changelist assignments.
The same file, verification and restore limits as for sidequest backups apply.

## Sidequest net-change backups

`sd pack -s <name> -o <external-file.dpk>` exports one DPK for a registered active
local sidequest. Run it from the origin or another worktree of the same repository.
Inside the child, `-s .` selects the current registered sidequest.
`sd diff -s <name>`, `sd tdiff -s <name>`, and `sd vdiff -s <name>` use the
same net payload read-only. Do not combine `sd pack -s` with a changelist
operand, `-p`, `-i`, or `-v`.
The recorded profile directory is authoritative. If it is absent, export uses
the standard user profile without changing workspace configuration.

The export compares the unique merge base of the immediate local origin ref
and sidequest HEAD with the final state in the child. It does not fetch.
The recorded base must still be an ancestor of both tips. Missing refs,
missing or mismatched worktree registration, inactive/unknown sidequests,
paused refresh transactions, unrelated or ambiguous history, stale registration,
unfinished operations, and conflicts fail without a fallback to another HEAD.
Submitted changes, every pending changelist, and all nonignored untracked and
raw working edits contribute to one final endpoint per path. Ignored files do
not participate. Net reversions disappear. Base and final presence
determine add, edit, or delete, regardless of a pending file's HEAD-relative action.
Original facets use base-tree attributes. Changed facets retain exact raw bytes.
Base checkout conversion preserves stored CRLF and automatic binary content,
while explicit text attributes retain native checkout behavior.
An unchanged sidequest produces a valid zero-record archive.

The source HEAD, refs, index, pending state, and chunk assignments are not
rewritten. A source lease coordinates Soda operations; repeated capture checks
detect changes in files and control state before publication. The lease does
not block external editors. A detected change fails the export. The archive is
written to a temporary file, flushed, and decoded for verification before atomic
publication without overwrite. The existing output parent directory must be
outside all repository worktrees and Git metadata. Use a new output filename
for each backup.
Publication requires filesystem hard-link support. An unsupported filesystem
fails without publishing an archive.

The result reports `sidequest`, `file`, `fileCount`, `paths`, `base`, `head`,
`readOnly`, and `provenance`. Manifest provenance adds `sourceSidequest`,
`sourceBase`, `sourceRecordedBase`, `sourceOriginRef`, and `sourceOriginHead`
to the normal source fields. Small backups remain version 6; backups with more
than 100 records use version 7 and require an upgraded reader.
`sourceRepoRoot` identifies the source child worktree, not the invoking origin.

Restore with ordinary `sd apply <backup.dpk>` in a clean workspace at the
reported base, with matching base checkout bytes. The correct base repository
must be available. This is a final-state delta, not a full history or workspace
backup. It does not preserve ignored untracked files, changelist or chunk
ownership, shelves, undo history, or file modes. Changed special files, mode
changes, text/binary type changes, unrepresentable paths, and case collisions
fail explicitly. Unmaterialized skip-worktree paths retain their indexed
content; combining them with pending attribute changes is refused.

## Container

A `.dpk` file is a standard PKZIP archive (magic bytes `50 4B 03 04`). Entries inside use store or deflate compression. Filenames inside the archive are ASCII; UTF-8 is not used.

## Required entry: `_MANIFEST`

A plain-text file at the top of the archive, ASCII, line-oriented. Each line is `Key:Value`. Lines are terminated by LF (`\n`); a trailing CR is tolerated on read.

### Header lines (fixed order)

```
VerSDPak:<integer>            mandatory; soda writes 6 or 7; apply reads 1-3 and 6-7; diff reads 1-7
Port:<host>:<port>            v3+; soda writes a synthetic value
User:<user>                   any text; soda emits config user.name
Client:<clientname>           any text; soda emits config pack.client
Datime:<unix-seconds>         seconds since epoch
Description:<text>            may appear multiple times for multi-line
```

`Description` lines are concatenated with LF separators when the pack is applied. The header ends when the first per-file record (a line starting with one or more digits followed by `:`) appears.

Writers may add `X-Soda-<key>:<value>` provenance headers. Readers preserve these
keys and values without interpreting unknown entries. The native writer emits
`sourceRepoRoot`, `sourceWorktree`, `sourceHead`, and `sourceRef`.

### Per-file record lines

Format depends on `VerSDPak`:

```
version 1: <seqno>:<action>:<type>:<depotspec>:<base>
version 2: <seqno>:<action>:<type>:<depotspec>:<base>:<mappedspec>
version 6: <seqno>:<action>:<type>:<ocd>:<depotspec>:<base>:<mappedspec>
version 7: <seqno>:<action>:<type>:<ocd>:<depotspec>:<base>:<mappedspec>
```

soda writes record-format version 6 when every sequence number is at most 99, preserving the existing small-archive encoding. It writes version 7 when any sequence number is greater than 99. Version 7 uses the version-6 record layout. soda reads record-format versions 1, 2, 3, 6, and 7 (version 3 uses the version-2 record layout but with a version-3 header).

There is no 100-file limit. Sequence IDs retain the `u32` representation bound. Older strict readers must be upgraded before they can restore a version-7 archive.

Field definitions:

- `seqno` — versions 1, 2, 3, and 6 require exactly 2 decimal digits (`00` through `99`). Version 7 uses canonical ASCII unsigned decimal `u32`, padded to a minimum of 2 digits (for example, `00`, `99`, `100`, and `4294967295`). Leading zeroes beyond the minimum width, signs, whitespace, and values above `u32::MAX` are invalid. The sequence identifies the file within the pack and matches the filename prefix of its facet entries in the zip.

The read-only diff reader preserves its broader legacy support: versions 1 through 6 accept unsigned decimal sequence IDs without the strict reader's two-digit restriction. Version 7 requires canonical sequence IDs in both readers.
- `action` — one of `edit`, `add`, `delete`, `branch`, `integrate`. soda writes only `edit`, `add`, `delete` and rejects `branch` / `integrate` on apply with a clear error.
- `type` — one of `text`, `binary`. soda writes only these; other variants seen in older packs are rejected when applied.
- `ocd` — three characters, one per facet (orig, changed, diff).
- `depotspec` — server-side depot path, e.g. `//depot/path/to/file.txt`.
- `base` — base revision number as a positive integer (text), or `0` for adds.
- `mappedspec` — client-side path. soda emits the depot path verbatim (no client view rewriting). Apply ignores it on incoming packs. A shelf uses it for a rename: the `add` record of the new path has the old depot path here, and a `delete` record for the old path follows. The delete record is absent if the shelf has another record for the old path, or if only the case of the name changed. An older `sd` restores such a shelf as a delete and an add.

DPK records carry content and file type, but no executable-mode field. Pack and apply therefore preserve the existing destination mode for an edit and do not promise mode transfer for a newly created path.

### Integration adjunct records (version 4 and later)

Lines of the form `<seqno>+<intno>:<how>:[<undo>:]<donorspec>:<srev>:<erev>` follow the main record they extend. soda does not write these and refuses to apply packs that contain them.

## OCD encoding

The OCD field is exactly three characters, indicating which of the three facet files exist in the archive for this record:

```
position 0  orig    'o' present, '_' '-' '~' absent
position 1  changed 'c' present, '_' '-' '~' absent
position 2  diff    'd' present, '_' '-' '~' absent
```

The absent marker carries no semantic weight for soda. On write, soda emits `_` as the absent marker.

Action / type / OCD combinations soda writes:

| Action  | Type   | OCD   | Facets present |
|---------|--------|-------|----------------|
| edit    | text   | `oc_` | orig + changed |
| edit    | binary | `oc_` | orig + changed |
| add     | text   | `_c_` | changed |
| add     | binary | `_c_` | changed |
| delete  | text   | `o__` | orig |
| delete  | binary | `___` | (none) |

soda always carries a full `changed` facet for non-delete records, so the recipient never needs to reconstruct content from a diff.

## Facet entries inside the archive

For each per-file record, the archive contains zero to three entries named with the following stem:

```
stem = sprintf("%02d_%s_v%s", seqno, leaf, baseRev)
```

where `%02d` is a minimum width of two digits and `leaf` is the last path segment of `depotspec` (everything after the last `/`).

The three facet entries are named:

```
orig    stem            (no suffix)
changed stem + "_changed"
diff    stem + "_diff"
```

An entry is present in the zip if and only if the corresponding OCD position is one of `o`, `c`, `d`.

Facet contents:

- `orig` — exact bytes of the file at `base` revision, in git's stored blob (clean) form. No line-ending normalization is applied on top.
- `changed` — exact bytes of the file in the change package. Ordinary pending-change packs use stored blob form, so both facets share one form. For a text edit whose chunks are split across changelists, the pending-pack facet is rebuilt as `orig` plus only that changelist's chunks. That rebuild runs in checkout form and is cleaned back to blob form for the archive. A shelf also has the provenance header `X-Soda-BaseCommit`, the `HEAD` commit at save time, so restore can prove what each side changed. Shelf archives keep raw selected checkout bytes for each changelist, including text line endings and sibling chunks excluded from the selected owner.
- `diff` — a diff-style facet when present. soda does not generate diff facets and does not apply records that depend on them.

`base` revision policy: soda emits a synthetic integer (`1` for edit and delete records, `0` for add records). The true content identity check on apply is byte-for-byte comparison of the `orig` facet against the working tree, not the integer value.

## Apply semantics

`soda apply <file.dpk>` performs the following in order:

1. Open the archive, extract `_MANIFEST` to a temp dir.
2. Parse and validate the manifest (version range, required header fields, recognized actions/types).
3. Preflight every record:
   - `add`: target path must not exist in the working tree.
   - `edit`: target path must exist; the working-tree bytes must match the `orig` facet unless the user overrides the check.
   - `delete`: target path must exist.
4. If preflight passes, create a new pending change and apply each record.
5. Record each affected file in the new pending change with the original action.

On preflight failure: nothing on disk is mutated, no pending change is created, and soda exits non-zero with the offending record's error.

## Pack semantics

`soda pack <change>` writes a `.dpk` package for one change. `soda pack --from-diff <bundle.json> [-o <file.dpk>]` writes the same version-6 or version-7 package from a native diff bundle without reading a pending changelist:

1. Load the change.
2. For each file in the change, classify the action and type.
3. Compute facets:
   - `add`: changed = current working file content. No orig, no diff.
   - `edit`: orig = base content; changed = current content.
   - `delete`: orig = base content. No changed, no diff.
4. Build `_MANIFEST` with header data and one record per file.
5. Stream the manifest and each record's facets into the zip.

soda writes archives with deflate compression for facets larger than 64 bytes and store for smaller ones.

Pending-change packs and `sd shelf save <change>` check the selected file paths
against the structured carried-conflict store under the pending lock. An
unresolved carried conflict stops archive creation and identifies the change and
conflicting paths. A different change with no conflicting paths can still be
packed or shelved. An incomplete carried-worktree recovery stops both operations.
Malformed conflict state is an error, not permission to package conflict markers.

After you edit the conflict and run `sd resolve <path>`, the change can be packed
or shelved. Shelf archives retain raw checkout bytes for the selected
changelist. Cleanup removes only the selected owner's chunks and restores the
remaining sibling ownership and bytes. Whole-file tracked edits return to their
recorded opening revision, which can differ from HEAD after carried work moves
to a new commit. When another chunk in the same file has since advanced HEAD,
cleanup validates against the current HEAD's worktree-form bytes rather than
stale opening bytes. A refused shelf
does not publish an archive or clear the source change.

### `pack --from-diff` input

The bundle may be a JSON array or an object containing a `records`, `items`, `results`, `resultSet`, `entries`, or `data` array. This accepts the complete JSON result from `sd diff` without first extracting `data`. A single `record` object is also accepted. Records with `kind:meta` are skipped. Records with `action` equal to `add`, `edit`, or `delete` are converted; other action values are ignored.

Each converted record uses `depotSpec` (or `path`) for the depot path, `mappedSpec` (or the depot path) for the mapped path, and `baseRev` (defaulting to `0` for adds and `1` otherwise). Paths without the `//depot/` prefix are normalized by adding it. Explicit `type` selects the file type; `format` is used only when `type` is absent for compatibility with legacy bundles. The value `binary` selects binary; all other values select text. A diff presentation such as `format: unified` does not override `type: binary`.

Facet data is read from `orig` and `changed`, their `Data`, `Blob`, `Bytes`, `Content`, `Text`, `Value`, or `Base64` variants, or the same names under `payload` or `facets`. Facets may be inline UTF-8 strings, base64 strings, byte arrays, data URLs, or objects with `encoding` plus `content`/`data`/`buffer`/`value`. The required facets are `orig` and `changed` for edits, `changed` for adds, and `orig` for text deletes. Missing required facets are rejected; no converted record is silently dropped. Binary deletes carry no facet.

Records retain their bundle order when `seqno` and facet names are assigned. This matches the TypeScript transform and keeps archive reconstruction stable for ordered inputs.

The command writes `diff.dpk` by default when `-o` is omitted. It writes the normal version-6 or version-7 manifest metadata according to the assigned sequence numbers, and the same `X-Soda-sourceRepoRoot`, `X-Soda-sourceWorktree`, `X-Soda-sourceHead`, and `X-Soda-sourceRef` provenance headers as pending-changelist packs.

## Clean recovery archives

`sd clean` writes a version-6 or version-7 DPK recovery archive before deleting a non-empty clean plan, depending on the assigned sequence numbers. Each planned path is an `add` record with a `changed` facet containing the exact working-tree bytes. Text and binary file types are preserved. The archive is written under `clean-recovery` in the configured profile directory, with a deterministic name in the form `clean-<safe-worktree>-<timestamp>.dpk`; characters outside ASCII letters, digits, `_`, `.`, and `-` in the worktree name are replaced with `_`.

Dry-run output reports the planned files (`planned`), planned empty directories (`plannedDirs`), the file count (`count`), and the recovery path without writing the archive. A plan with no files (including empty-directories-only runs) reports `recovery: null` and does not publish an archive. Recovery publication remains before deletion so a failed deletion can restore already removed files from the same DPK records.

## DPK diff rendering

`sd diff -p <file.dpk>` and `sd diff --from-dpk <file.dpk>` read a DPK archive as a portable, read-only diff source. The file-backed read path uses a buffered seekable reader and does not first copy the complete archive into a second byte buffer. The command returns a bundle whose first record has `kind:meta`, `source:dpk`, `readOnly:true`, the resolved `archive` path, the archive `version`, its joined `description`, and manifest `provenance`. The command does not initialize or read a Soda workspace.

Canonical `edit`, `add`, and `delete` records with `text` or `binary` types become `kind:file` records. They include `path`, `oldPath`, `newPath`, `action`, `format`, `type`, `readOnly`, `depotSpec`, `baseRev`, `mappedSpec`, `ocd` when present, and a `passthrough` list of archive facet names. Text facets are normalized from CRLF to LF and rendered as unified hunks with `additions` and `deletions`; binary records have an empty `diff` and zero line counts. Read-only decoding retains payloads only for facet entries selected by the manifest. Version-6 and version-7 records use their OCD declarations (`o`, `c`, and `d`) to select `orig`, `changed`, and `diff`; legacy version 1, 2, and 3 records infer facet presence from archive entry names. Unreferenced archive entries remain name-visible but are not copied into the returned facet map. If a selected facet entry is absent, its read-only rendering uses empty bytes.

Legacy version 1, 2, and 3 records have no OCD field. The renderer infers facet presence from the archive entries. Unsupported actions and file types are returned as `kind:opaque` records with `opaqueType:record` and an `opaqueData` JSON string containing the sequence, action, type, OCD, depot and mapped specs, base revision, and facet stem. Malformed ZIP or manifest structure fails with a clear error. DPK source selection cannot be combined with other diff source selectors.

### Read-only Soda diff result envelope

`sd pack -p` accepts the full read-only Soda diff result envelope as input. The
envelope contains data rows for the file records and a revrange meta row. The
shared bundleStore once on the revrange meta row holds the content bundles.
Data rows identify the content they need with `bundleRef` values rather than
copying the store. bundleRef resolution follows each data row's reference into
that shared store before the corresponding facet is written to the archive.

Packing resolves the envelope only for archive output. The source input remains unchanged. Soda does not rewrite the revrange diff, data rows, meta row, bundleStore, or bundleRef values.

## Unsupported combinations

The following produce a clear refusal:

- `branch` / `integrate` actions and their adjunct records.
- file types beyond the handled text and binary cases.
- format versions 4 and 5 on read (write supports versions 6 and 7; read supports versions 1, 2, 3, 6, and 7).
- type-change records.

The primary use case is to round-trip a single change through a `.dpk` package
for transport or archival.
