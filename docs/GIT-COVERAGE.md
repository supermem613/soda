# Git coverage: what soda covers, and when to fall back to git

soda is an agent-first overlay on git. The intent is that you live in `sd` for the day-to-day version-control loop and reach for raw `git` only where this document says to. This file maps the common git workflows, then calls out the soda-native capabilities that do not have a direct git equivalent.

## Legend

- ✅ **soda verb** — a first-class soda command covers this git workflow.
- 🟡 **partial** — soda covers the common case; the noted gap falls back to git.
- 🔁 **raw git** — no soda verb by design or not yet; run plain `git`.
- ✨ **soda-native** — a capability git has no concept for.

## The daily edit loop

| You know (git) | soda | Coverage |
| --- | --- | --- |
| `git status` | `sd status` | ✅ Opened files and pending changes are grouped by change. |
| `git add <f>` | (just edit the file) | ✅ Edits are auto-discovered into the default change on the next soda command. |
| `git add <new-file>` | (just create the file) | ✅ Adds are auto-discovered. |
| `git rm <f>` | (just delete the file) | ✅ Deletes are auto-discovered. |
| `git diff` | `sd diff` | ✅ Opened-file diff is available in structured form. |
| `git commit -m "…"` | `sd submit -d "…"` | ✅ Submits the opened change. |

## Package checkpoints and replay

| You know (git) | soda | Coverage |
| --- | --- | --- |
| checkpoint a change outside git history | `sd pack` | ✨ Writes a portable `.dpk` package for the current change. |
| replay a checkpoint into the workspace | `sd apply` | ✨ Reads a `.dpk` package, validates the manifest, and replays the change into the current repo. |

`soda pack` and `soda apply` are the native package workflow. A `.dpk` package carries the archive and manifest contract described in [`PACK-FORMAT.md`](./PACK-FORMAT.md), so a single change can be shipped, stored, and replayed without rewriting git history.
