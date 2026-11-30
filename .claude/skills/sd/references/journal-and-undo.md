# Journal, undo, and redo (`sd journal`, `sd undo`, `sd redo`)

Soda records every captured local `sd` command in the main repository's
`.sd/journal/` (linked worktrees and sidequests route to that shared main
workspace). The journal is local-only and never transmitted.

Use `sd history` for commits and streams; use `sd journal` for the low-level
forensic command timeline and explicit snapshot-backed undo/redo.

## Querying the journal (`sd journal`)

```text
sd journal                                # recent operations (default limit 50)
sd journal -m <n>                         # limit result count
sd journal -s <iso-timestamp>             # operations at or after ISO timestamp
sd journal -c <command>                   # filter by command name (e.g. submit, sync)
sd journal -t ok|error                    # filter by end status
sd journal <eventId>                      # inspect one event in detail (incl. lifecycleHooks)
sd journal undoable [-m <n>]              # list operations eligible for `sd undo`
sd journal redoable [-m <n>]              # list undone operations eligible for `sd redo`
```

Each captured command records command/argv, worktree, stream, sidequest, event
ID, timestamps, exit status, capped output preview, recovery metadata, and
structured `lifecycleHooks` results. Do not parse `outputPreview` as durable
state; use explicit recovery artifacts (`sd recovery export`, `.dpk` packs,
shelves) for durable backups.

## Targeted undo and redo (`sd undo`, `sd redo`)

Undo and redo always require an explicit journal `<eventId>`—there is no
implicit "undo last" pointer. Undo follows strict LIFO order across eligible
operations on the local stack.

```text
sd journal undoable                       # find the eligible eventId
sd undo -n <eventId>                      # preview undo without restoring state
sd undo <eventId>                         # restore pre-command snapshot
sd journal redoable                       # find the undone eventId
sd redo -n <eventId>                      # preview redo without restoring state
sd redo <eventId>                         # re-apply the undone operation
```

Coverage and boundaries:

- Captured local operations with snapshot undo/redo include `submit`, `assign`,
  `move`, `remove`, `stream`, `shelf`, `change`, `revert`, `reword`, `chunk`,
  and `rewind`.
- Read-only commands (including `sd status`, `sd diff`, `sd tdiff`, `sd vdiff`)
  preserve redo history and never enter the undo stack.
- `sd unsubmit` is a typed recovery exception (uses its own versioned
  transaction and recovery ref rather than the undo stack).
- Undo/redo is current local workspace recovery—not remote backup. It cannot
  recover missing Git objects or undo external non-`sd` edits made after the
  operation.

## Undo storage hygiene

Undo snapshot retention is bounded oldest-first by three config keys:

| Key | Default | Meaning |
| --- | --- | --- |
| `journal.undo.maxEntries` | `50` | Max retained undo operations before eviction |
| `journal.undo.maxBytes` | `1073741824` (1 GiB) | Max measured bytes across retained undo snapshots |
| `journal.undo.minEntries` | `10` | Minimum newest operations always preserved |

Override with `sd config set journal.undo.maxEntries <count>` (and matching
`maxBytes` / `minEntries` keys).

Reclamation behavior:

- `sd doctor` reports counts of unreachable undo snapshots and stale temp files
  only when grace-expired residue exists; clean scans emit no undo-hygiene
  record, and in-grace objects are never flagged.
- `sd doctor fix` revalidates under the undo writer and reclamation lease,
  deletes all grace-expired unreachable objects in one pass, and reports
  `reclaimedBytes`. If the lease is busy, it deletes nothing and reports the
  busy lease.
