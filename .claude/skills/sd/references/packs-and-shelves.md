# Packs (`.dpk`) and shelves (`sd pack`, `sd apply`, `sd shelf`)

Soda provides two `.dpk`-backed snapshot mechanisms outside Git history:

- **Packs (`sd pack` / `sd apply`)**: portable, explicit `.dpk` files you can
  version by step, rewind to, inspect, verify, or copy to another machine.
- **Shelves (`sd shelf`)**: local repo-managed snapshots under
  `.sd/shelves/<id>.dpk` for quick context switching.

Keep-local pending entries from `sd remove -u` cannot be packed into `.dpk`
archives or saved to shelves.

## Portable packs (`sd pack`)

```text
sd pack                             # pack non-empty default CL (else sole non-empty CL) to <cl>.dpk
sd pack <cl> -o <file.dpk>          # pack a named CL to an explicit output path
sd pack -u -o C:\backups\work.dpk  # current branch: unpushed commits plus all working changes
sd pack -u -r origin/main -o C:\backups\local.dpk  # explicit local comparison, no network
sd pack -p <diff.json> [-o <file>]  # pack a captured `sd diff` JSON bundle
sd pack -s <name> -o <file.dpk>     # back up net changes of an active sidequest (`.` = current child)
sd pack -i <file.dpk>               # inspect a .dpk archive manifest and records
sd pack -v <file.dpk>               # verify a .dpk archive's integrity
```

Branch backup rules (`sd pack -u`):

- Use the live bound push destination. For an unbound or never-pushed branch,
  or offline work, pass a known local comparison ref or commit with `-r`.
  Do not guess the branch. The local tracking ref can be stale.
- Includes all pending CLs and nonignored new files. Later edits replace
  committed content. Fully reverted changes disappear. No push or source edits.
- Use a new external `-o` path as for `-s`. Do not combine with a change,
  `-s`, `-p`, `-i` or `-v`. Verify with `sd pack -v <file.dpk>`.
- Save `data[0].base` (the unique merge base). Run `sd apply` in a clean
  checkout at that commit. This restores one pending change, not commit
  history or the original CL and chunk assignments.

Sidequest backup rules (`sd pack -s`):

- Captures submitted, pending, and raw non-ignored changes for a registered
  active sidequest without modifying source state.
- Requires an explicit `-o <file.dpk>` located **outside** all source worktrees
  and Git metadata, and the destination file must not already exist.
- Excludes positional `<change>`, `-p`, `-i`, and `-v`.
- Restoring requires the matching available base commit.

## Applying packs (`sd apply`)

```text
sd apply <file.dpk>                          # apply into a newly minted pending CL
sd apply <file.dpk> -c <cl>                  # apply into a named/existing pending CL
sd apply -f <file.dpk>                       # bypass base-revision mismatch and overwrite working files
sd apply -n <file.dpk>                       # preview apply plan without mutating workspace
sd apply -n -d "<text>" <file.dpk>           # preview and annotate planned apply actions (-d requires -n)
```

## Pack-per-step checkpoint and rewind loop

Keep provisional agent turns outside branch history:

| Goal | Command |
| --- | --- |
| Checkpoint current step | `sd pack default -o ~/.sd/steps/<proj>/01-step.dpk` |
| Inspect a pack | `sd pack -i <step.dpk>` or `sd diff -p <step.dpk>` |
| Inspect one record's base/post bytes | `sd materialize <path> -s <sequence>` |
| Apply a snapshot on another machine | `sd apply <step.dpk>` (or `-f` if `HEAD` moved) |
| Rewind to an earlier step | `sd revert -a && sd apply -f <step.dpk>` |

Addition caution during rewind:

- `sd revert -a` deletes opened pending additions from disk without creating a
  shelf archive.
- `sd apply -f` only writes paths contained in the pack.
- Pack or shelve any additions you want to preserve before running `sd revert -a`.

## Shelves (`sd shelf`)

Shelves archive pending changes locally under `.sd/shelves/<id>.dpk`, addressed
by an immutable shelf ID (`s-...`).

```text
sd shelf save [cl]        # archive CL, restore tree to have-rev, drain CL, print shelf ID
sd shelf list             # list existing shelves and their metadata
sd shelf show [id]        # show files in a shelf (omitted ID uses sole shelf)
sd shelf restore [id]     # 3-way merge shelf onto current HEAD into default CL and pop shelf
sd shelf delete <id>      # discard a shelf without restoring (explicit ID always required)
```

`sd shelf restore` flags:

| Flag | Effect |
| --- | --- |
| `-c <cl>` | Restore into target pending CL (default: `default`) |
| `-p` | Keep the shelf after restoring instead of consuming it |
| `-f` | Take shelved WIP whole-file instead of 3-way merging onto `HEAD` |
| `-n` | Preview the restore merge plan without mutating the workspace |
| `-d <text>` | Describe planned restore actions (requires `-n`) |

Rules:

- `sd shelf save` is one-way: it writes the archive (including added files),
  restores the working tree to have-rev, and drains the CL—no manual revert
  needed. If selected files change mid-operation and no longer match the
  archive, cleanup stops and preserves both archive and working tree.
- Omitting `[cl]` on `save` selects the non-empty `default` CL, else the sole
  non-empty pending CL, and refuses with candidates when ambiguous.
- Omitting `[id]` on `show` or `restore` selects the sole shelf and refuses when
  zero or multiple shelves exist.
- A rename stays one rename through save and restore (`action: "move"` with
  `oldPath`), also if `HEAD` changed the old file. Save refuses if a file exists
  again at the old path: assign or remove that file first.
- If `HEAD` and the shelf changed the same lines, or one side deleted a file that
  the other changed, or both changed a binary file, restore records a conflict.
  Use `sd conflicts`, then `sd resolve <path> -r mine` (shelf) or `-r other` (HEAD). Binary
  and delete conflicts have no markers.
- Address shelves by ID (`s-...`), not source CL name (stored only as metadata).
