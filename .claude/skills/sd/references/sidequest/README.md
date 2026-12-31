# Sidequest workflows

Sidequests are isolated Git worktrees managed by soda with lifecycle tracking,
origin refresh/fold-back, dependency setup (including ReFS Copy-on-Write clones
on Windows), and optional PR-target bindings.

## Guides

- [Start, work, metadata, and recovery](start.md)
- [Refresh and finish locally](finish.md)
- [Pull a PR target into a bound sidequest](target-pull.md)

## Complete sidequest verb map

| Verb | Purpose |
| --- | --- |
| `sd sidequest start <name> [-l <dir>] [-O <id>] [-e <stream>] [-M <rebase\|merge>] [-s <mode>] [-w <path>...] [-p <k=v>...]` | Create an isolated sidequest worktree (local or PR-backed with `-e`) |
| `sd sidequest list` | List active, published, orphaned, and recorded sidequests |
| `sd sidequest path <name>` | Print the worktree path for `<name>` |
| `sd sidequest status <name>` | Show detailed lifecycle, binding, and staleness state for `<name>` |
| `sd sidequest refresh [name]` | Absorb origin changes into the sidequest before finish |
| `sd sidequest finish [name] [-n] [-f] [-F <mode>] [-a] [-O <id>] [-d "<desc>"]` | Finish local work. New rebase sidequests squash by default. `-F preserve` keeps individual commits. |
| `sd sidequest close <name>` | Close a published sidequest cleanly after remote merge |
| `sd sidequest abandon <name> [-f]` | Discard a sidequest (`-f` drops uncommitted work) |
| `sd sidequest reclaim [name]` | Reclaim orphaned sidequest directories after inside-sidequest finish |
| `sd sidequest review <name>` | Inspect review/PR diff and binding state for a sidequest |
| `sd sidequest inspect <mergeCommit\|name>` | Inspect finish receipt metadata for a finished sidequest |
| `sd sidequest history` | List finished sidequests and their receipts |
| `sd sidequest diagnose <name>` | Inspect sidequest health before recovery |
| `sd sidequest recover <name> -t <rev>` | Reset a broken sidequest stream and worktree to a known-good tip |
| `sd sidequest metadata <name> [-p <k=v>] [-u <key>] [-x] [-i <k=v>]` | Read or CAS-update opaque string metadata pairs |

## Key lifecycle rules

- **Policy kill switch**: setting `sidequest.enabled` to `false` blocks `start`,
  `finish`, `refresh`, `recover`, and sidequest `sync` while keeping read and
  cleanup commands (`list`, `path`, `status`, `review`, `inspect`, `history`,
  `diagnose`, `metadata`, `close`, `abandon`, `reclaim`, `pack -s`) available.
- **Local vs. bound/published**: local sidequests fold back via
  `refresh` → `finish`. Published sidequests use `close` or `abandon` instead
  of local `finish`.
- **Ordinary `sd sync` on a bound sidequest**: pulls and pushes only its bound
  source branch. If it conflicts, `sd continue` finalizes the merge
  without publishing it; check it, then run `sd push`. Target pull (`sd pull <recorded-target>`)
  remains explicit and separate.
- **Explicit push target**: `sd push <branch> -t <target>` records explicit PR
  target provenance (repository-default target is the fallback when omitted).
- **Backup without mutation**: `sd pack -s <name> -o <external.dpk>` (`.` for
  current child) snapshots submitted, pending, and raw non-ignored work into an
  external `.dpk` (see [Packs and shelves](../packs-and-shelves.md)).

