# Pack (DPK) format reference

This document is the spec soda implements for `sd pack` and `sd apply`. The
format described here is a `.dpk` archive — a clean-room compatible
implementation of the change-package format used by Microsoft's internal
`sdp` / SDPack tooling. soda was written without translating, importing,
or paraphrasing any code from Microsoft sources. The spec below captures
only the publicly observable byte layout of `.dpk` files, which is not
itself copyrightable.

## Design principle: one change, two forms

A single logical change can be carried in two first-class forms. A pack is an
explicit recovery artifact. The journal is forensic evidence; the pack or a
recovery export is the state artifact that restores recoverable work.

- `sd pack` writes the portable `DPK` archive form for transport and archival.
- `sd diff` emits the inspectable lossless change-bundle form for tooling and
  rendering.
- `sd diff --stream <name>` emits the aggregate stream bundle as a read-only
  preview. The DPK <-> diff transform is the canonical round-trip target; `sd
  apply` is a separate execution path and is not required for a record to be
  representable losslessly.

Unified patch text remains a derived projection over that change bundle, not the
canonical source of truth. The implementation-level bundle fields are the ones
that can be carried in both the archive and the diff view today:

- `action` (`edit`, `add`, `delete`)
- `type` (`text`, `binary`)
- `ocd` (which content facets exist)
- `depotSpec` / `baseRev` / `mappedSpec`
- the content facets (`orig`, `changed`, optional `diff`)

The DPK archive is the transport form; the diff bundle is the inspectable form,
and the same logical change can round-trip through both without requiring apply
support.

## Container

A `.dpk` file is a standard PKZIP archive (magic bytes `50 4B 03 04`).
Entries inside use store or deflate compression. Filenames inside the
archive are ASCII; UTF-8 is not used.

## Required entry: `_MANIFEST`

A plain-text file at the top of the archive, ASCII, line-oriented. Each
line is `Key:Value`. Lines are terminated by LF (`\n`); a trailing CR is
tolerated on read.

### Header lines (fixed order)

```
VerSDPak:<integer>            mandatory; soda writes 6, reads 1-6
Port:<host>:<port>            v3+; soda writes a synthetic value
User:<user>                   any text; soda emits config user.name
Client:<clientname>           any text; soda emits config pack.client
Datime:<unix-seconds>         seconds since epoch
Description:<text>            may appear multiple times for multi-line
```

`Description` lines are concatenated with LF separators when the pack is
applied. The header ends when the first per-file record (a line starting
with one or more digits followed by `:`) appears.

### Per-file record lines

Format depends on `VerSDPak`:

```
version 1: <seqno>:<action>:<type>:<depotspec>:<base>
version 2: <seqno>:<action>:<type>:<depotspec>:<base>:<mappedspec>
version 6: <seqno>:<action>:<type>:<ocd>:<depotspec>:<base>:<mappedspec>
```

soda writes record-format version 6 only. soda reads record-format
versions 1, 2, 3, and 6 (version 3 uses the version-2 record layout but
with a version-3 header).

Field definitions:

- `seqno` — zero-padded 2-digit decimal. Identifies the file within
  the pack; matches the filename prefix of the facet entries in the
  zip.
- `action` — one of `edit`, `add`, `delete`, `branch`, `integrate`.
  soda writes only `edit`, `add`, `delete` and rejects `branch` /
  `integrate` on apply with a clear error.
- `type` — one of `text`, `binary`. soda writes only these; `apple`,
  `symlink`, and other variants seen in older version-3 packs are
  rejected on read.
- `ocd` — three characters, one per facet (orig, changed, diff).
  See "OCD encoding" below.
- `depotspec` — server-side depot path, e.g. `//depot/path/to/file.txt`.
- `base` — base revision number as a positive integer (text), or `0`
  for adds.
- `mappedspec` — client-side path. soda emits the depot path verbatim
  (no client view rewriting). Apply ignores it on incoming packs.

### Integration adjunct records (version 4 and later)

Lines of the form `<seqno>+<intno>:<how>:[<undo>:]<donorspec>:<srev>:<erev>`
follow the main record they extend. soda does not write these and
refuses to apply packs that contain them (clear error pointing at the
unsupported action).

## OCD encoding

The OCD field is exactly three characters, indicating which of the three
facet files exist in the archive for this record:

```
position 0  orig    'o' present, '_' '-' '~' absent
position 1  changed 'c' present, '_' '-' '~' absent
position 2  diff    'd' present, '_' '-' '~' absent
```

The "absent" character chosen carries no semantic weight for soda — all
three are treated equivalently on read. On write soda emits `_` as the
absent marker, matching the most common pattern in the surveyed corpus.

Action / type / OCD combinations soda writes:

| Action  | Type   | OCD   | Facets present |
|---------|--------|-------|----------------|
| edit    | text   | `oc_` | orig + changed |
| edit    | binary | `oc_` | orig + changed |
| add     | text   | `_c_` | changed |
| add     | binary | `_c_` | changed |
| delete  | text   | `o__` | orig |
| delete  | binary | `___` | (none) |

soda always carries a full `changed` facet for non-delete records, so
the recipient never needs to reconstruct content from a diff. This is
the simplest interoperable choice — SDPack readers accept any valid OCD
pattern, including the `oc_` form for text edits.

On read, soda accepts any OCD pattern produced by SDPack. soda can
**apply** a record only when the `changed` facet is present (or the
record is a delete with `orig` present). Records using `o_d` or `_cd`
(diff-only text edits common in SDPack-generated packs) parse without
error but `sd apply` refuses them with a clear message — soda does
not implement the normal-diff `396c396,398` reconstruction.

## Facet entries inside the archive

For each per-file record, the archive contains zero to three entries
named with the following stem:

```
stem = sprintf("%02d_%s_v%s", seqno, leaf, baseRev)
```

where `leaf` is the last path segment of `depotspec` (everything after
the last `/`).

The three facet entries are named:

```
orig    stem            (no suffix)
changed stem + "_changed"
diff    stem + "_diff"
```

An entry is present in the zip if and only if the corresponding OCD
position is one of `o`, `c`, `d`.

Facet contents:

- `orig` — exact bytes of the file at `base` revision. Raw bytes; no
  line-ending normalization. For text files written on Windows this
  preserves CRLF; on Linux it preserves LF.
- `changed` — exact bytes of the file in the changelist's working state.
- `diff` — SDPack-style normal diff (e.g. `396c396,398` chunks) from
  `orig` to `changed`. soda does not generate diff facets and does
  not apply records that depend on them.

`base` revision policy: soda emits a synthetic integer (`1` for edit
and delete records, `0` for add records). The true content identity
check on apply is byte-for-byte comparison of the `orig` facet against
the working tree, not the integer value.

## Apply semantics

`sd apply <file.dpk>` performs the following in order:

1. Open the archive, extract `_MANIFEST` to a temp dir.
2. Parse and validate the manifest (version range, required header
   fields, recognized actions/types).
3. Preflight every record:
   - `add`: target path must not exist in working tree.
   - `edit`: target path must exist; HEAD blob must match the `base`
     revision content (`-f` to override; see Conflict resolution).
   - `delete`: target path must exist.
4. If preflight passes, mint a new pending changelist and apply each
   record:
   - `add` / `edit`: extract the appropriate facet (or apply the diff
     to the orig) and write to the target path.
   - `delete`: unlink the target path.
5. Record each affected file in the new pending CL with the original
   action.
6. Print `Change <newCl> created with N open file(s).` plus one
   `//depot/path#<rev> - opened for <action>` line per file.

On preflight failure: nothing on disk is mutated, no pending CL is
created, soda exits non-zero with the offending record's error.

## Conflict resolution

For `edit` records, soda compares the HEAD blob bytes against the
archive's `orig` facet. If they differ:

- Without `-f`: refuse with `<depot> - base revision mismatch (have
  HEAD, pack expects pre-image bytes)`.
- With `-f`: skip the orig check and use the `changed` facet content
  verbatim.

Records without a `changed` facet (`o_d`, `_cd`, etc.) cannot be
applied by soda even with `-f`. Apply refuses with
`<depot> - record requires diff-based reconstruction; soda does
not implement this. Use SDPack to apply.`

## Depot prefix on apply

soda recognizes the depot prefix `//depot/` and maps paths under that
prefix to `<repoRoot>/<rest>`. Records with any other depot prefix
(commonly `//<server>/<branch>/...` in corpus packs) are refused on
apply with `<depot> - depot prefix not supported; soda maps only
//depot/<path>`.

This is a deliberate safety stance. A pack from `//depot/devmain/src/foo.cpp`
applied against a repo rooted at the `devmain` branch would write to
`<repo>/devmain/src/foo.cpp` rather than the intended `<repo>/src/foo.cpp`.
Until soda supports user-configurable client views, prefix-mismatch
records are an error rather than a silent path mistake.

## Pack semantics

`sd pack <cl> [-o file.dpk]` packs a pending or submitted CL:

1. Load the CL (pending or submitted, by number).
2. For each file in the CL, classify action and type.
3. Compute facets:
   - `add`: changed = current working file content. No orig, no diff.
   - `edit`: orig = blob at have-rev. changed = current working file
     bytes (for pending) or post-CL blob (for submitted). For text,
     generate diff from orig to changed.
   - `delete`: orig = blob at have-rev. No changed, no diff.
4. Build `_MANIFEST` with header (port, user, client, datime,
   description) and one record per file.
5. Stream into the zip in this order: `_MANIFEST`, then each record's
   facets in `seqno` order.

soda writes archives with deflate compression for facets larger than 64
bytes and store for smaller ones.

## Current limitations

The following are explicitly out of scope today and produce a
clear refusal:

- `branch` / `integrate` actions and their `+<intno>:` adjunct records.
- `apple` / `symlink` file types.
- Apple resource fork side files (legacy version-3 layout).
- Shelf save / restore pack variants.
- Format versions 4 and 5 on read (write supports version 6 only;
  read supports versions 1, 2, 3, and 6).
- Type-change records (edit where post-type differs from pre-type).

These are well-understood extensions but are not needed for the
primary use case (round-trip a git commit / pending CL through a DPK
file for transport or archival).
