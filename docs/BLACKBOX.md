   # Legacy blackbox reference

   This document is retained only for migration context. The public documentation
   now describes the journal surface (`sd journal`, `sd history`) and the strict
   event-ID undo/redo flow.

   The runtime state moved from `<repo>/.sd/blackbox` to `<repo>/.sd/journal`.
   Legacy `.sd/blackbox` data migrates to `.sd/journal` during workspace repair
   (`sd doctor --fix`), and config entries under `journal.*` replace legacy
   `blackbox.*` settings.

   The journal remains the local forensic timeline for captured operations. It is
   still local-only, never transmitted or collected, and it is the source of the
   stable event IDs used by strict undo/redo. Explicit recovery artifacts remain the
   state that can actually be restored.
