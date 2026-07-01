# Journal: local event journal and recovery evidence

soda records local command and recovery activity in `<repo>/.sd/journal`.
`sd journal` is the public inspection surface for that append-only event stream.
The journal is local-only and never transmitted or collected. Treat it like any
other local developer data.

`sd history` is the public history surface: the stream-first view of submitted
work and current workspace state. `sd journal` is the lower-level view on the raw
event timeline. Undo and redo target explicitly identified journal events; they do
not fall back to an implicit "last event" or stack pointer.

## What lives in the journal

Each captured command writes a begin and end record. The journal stores:

- command name and argv
- cwd, worktree, stream, sidequest, and event ID
- timestamps, exit status, and a capped preview of stdout/stderr
- recovery metadata for snapshot-backed undo/redo

A journal event is the authoritative event ID used for strict undo/redo. The
event ID is stable and unambiguous for a captured operation; undo/redo must name
the event exactly.

## Recovery model

The journal is forensic evidence, not the only backup. Explicit recovery
artifacts (packs, recovery exports, shelves, carried conflicts, and other durable
workspace state) remain the authoritative state that can be restored. Journal
records help you discover the right recovery artifact and the event that produced
it.

## Migration and config

- Legacy `.sd/blackbox` data migrates to `.sd/journal` during workspace repair
  (`sd doctor --fix`).
- Config entries under `journal.*` replace legacy `blackbox.*` settings.
- The old `sd blackbox` surface is not the public command surface; the public
docs now point to `sd journal` and `sd history`.

## Public commands

- `sd history` — stream-first history view.
- `sd journal` — inspect the local journal and query events.
- `sd undo <event-id>` / `sd redo <event-id>` — replay snapshot-backed recovery
  by exact event ID.
