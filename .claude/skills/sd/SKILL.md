---
name: sd
description: |
  Use ONLY in a repo that contains a `.sd/` directory: when editing files or running version control there, or when the user says "merge", "pull", "sync", or "get latest". In a plain Git repo do not use this skill; use git, also for "merge". Covers organizing changes into named changelists, chunks, move/rename, remove/untrack, submit, unsubmit, reword, revert, rewind, clean, labels, streams, bind, compact, pull, push, sync, merge, conflict resolution, sidequests (start, refresh, finish, target-pull, metadata, review, recover), DPK packs, shelves, history/diff/blame inspection, journal/undo/redo, recovery/doctor/repair/hooks, or config/perf/diagnostics. Without `.sd/`, use it only if the user explicitly asks for Soda.
---

# sd — drive version control through soda, not git

Resolve `<skill-base>` from this skill's reported base directory. All paths that
use it are relative to that installed copy, not the repository working directory.

**Check first:** if the repository has no `.sd/`, stop reading this skill and do the
task with `git`. Do not suggest Soda or run `sd init`, unless the user explicitly
asks for Soda.

In a soda-managed repo (`.sd/` present), run version control through **`sd`**,
not raw `git`. Open the matching file in `references/` before running unfamiliar
or multi-step workflows.

## Non-negotiable rules

- **Single-letter flags only**: `sd` rejects all public `--long` flags and
  bundled `-ab` flags at runtime (exit 1), including `--limit`, `--max-count`,
  `--oneline`, and `-n` as a count (use `-m <count>` on `sd history`). Rejected flag errors
  include the command's `Usage:` in `hint` and `sd schema <command>` in `schema`.
  Use `-g <key>=<value>` before the command for ephemeral config overrides (for
  example `-g profile.home=<dir>`), and `--` for end-of-options.
- **JSON-only output**: parse `data` from stdout. Only `sd help`, `-h`, and
  `sd -V` emit plain text.
- **Adoption and off-ramp**: `.sd/` is created only by `sd init`, `sd clone`,
  `sd connect`, or `sd doctor fix`. Other commands fail loudly with
  `run \`sd init\`` until adopted (`sd status` returns a read-only Git snapshot
  with `"initialized": false`). `sd uninit` cleanly returns to plain Git.
- **Path selectors (`dir/...` vs `dir/*`)**: multi-file commands resolve selectors relative to `cwd`:
  - `dir/...` (or `./dir/...`): **recursive** — matches everything under `dir/` including subdirectories.
  - `dir/*` (or `./dir/*`): **single directory** — matches direct children of `dir/` only (never crosses `/`).
  - `.` or `...`: recursive under `cwd`; `*` matches one segment; `?` matches one character.
  - **Opened-file commands** (`assign`, `diff`, `chunks`, `revert`) reject bare directories (`src` / `src/`); pass `src/...` or `src/*` explicitly. `sd opened [path]` and **tracked-file commands** (`files`, `print`, `filelog`, `remove`, `rewind`) accept both bare directories and all selectors.
  - **Single-file commands** (`chunk`, `resolve`, `materialize`, `annotate`) require one literal file path.
- **No staging step; assign work out of `default`**: edits, additions, and
  deletions auto-track into `default` at chunk granularity. Move each task,
  turn, or unrelated fix into its own named CL as you work (`sd assign -c <cl>
  <files>` for whole files; `sd chunk -c <cl> <file:a-b>` for shared files so
  you never absorb another slice). Do not leave finished or parallel work in
  `default`.
- **No interactive viewers for agents**: never launch `sd vdiff` or `sd tdiff`
  from an agent; use `sd status`, `sd diff`, `sd opened`, and `sd describe`.
- **Sidequest review and finish**: use `sd diff -s <name>` from the origin to
  review committed and working changes together. New local sidequests rebase
  on refresh and squash on finish. Check `sd sidequest finish <name> -n`.
  Use `-F preserve` to keep individual commits. Repeat the override on finish.
- **No landing on red tests**: do not submit a CL or finish a sidequest while
  known tests fail. Fix or isolate failures and rerun the smallest relevant
  test first.
- **Freeze verified work before widening scope**: submit (if approved), isolate
  in a named CL (`sd assign` / `sd chunk`), or snapshot (`sd pack`) before
  follow-up work, replans, or speculative fixes.
- **Unexpected `sd` failure**: capture and inspect a bundle with
  `sd report create` → `sd report inspect <zip>` before root-causing.

## Resolving VCS mode from another skill

Skills that run across both soda and plain-Git repos must resolve mode instead
of guessing:

```text
node "<skill-base>\scripts\vcs-mode.mjs" [--cwd <path>]
```

Returns JSON with `mode` (`soda` or `git`), repo facts from `sd status`, and a
mode-correct `commands` map (`status`, `diff`, `diffStat`, `log`, `show`,
`blame`, `stage`, `commit`, `push`, `branchCreate`, `branchSwitch`, `revert`).
Exits `0` in any Git repo, `1` outside one, `2` on usage error—fail closed on
non-zero exit. Guard tests: `node --test scripts/vcs-mode.test.mjs` and
`node --test scripts/resolver-path-contract.test.mjs`.

## Everyday `git` → `sd` quick map

| You'd reach for | Use `sd` instead |
| --- | --- |
| `git status` | `sd status` (or `sd status -s` for fast summary) |
| `git diff --stat` | `sd diff -v stat` |
| `git add <f>` | Auto-tracked in `default`; `sd assign -c <cl> <f>` / `sd chunk -c <cl> <f:a-b>` |
| `git mv <src> <dst>` | `sd move [-f] [-n] [-c <cl>] <source...> <destination>` (handles case-only renames, CL/chunk ownership, undo) |
| `git rm <f>` / `git rm --cached <f>` | `sd remove [-n] [-c <cl>] <path...>` / `sd remove -u [-n] [-c <cl>] <path...>` (keep-local requires an ignore rule) |
| `git commit -m "..."` | `sd submit [files...] [-c <cl>] [-d "..."] [-T/-0/-x/-i]` (add `-p` to push). For reviewed default edits, preview with `sd submit -p -n -T <file>`, then use `sd submit -p -A <approvalToken> -T <file> -d "..."`. Check `detail.submit` on push failure. |
| `git commit --amend -m "..."` | `sd reword -d "..."` (or `-c <cl>`) |
| `git reset HEAD^` | `sd unsubmit` (single unpublished tip) or `sd unsubmit -a [-n]` (range) |
| `git checkout -- <f>` / `git revert <sha>` | `sd revert <f>` / `sd revert <sha>` / `sd rewind "<f>@<rev>"` |
| `git clean -fd` / `-fdx` | `sd clean [-n]` / `sd clean -x` (writes recovery `.dpk` first) |
| `git branch` / `switch` / `branch -d` | `sd stream` / `create` / `switch` / `delete` / `bind` / `unbind` / `compact` |
| `git fetch` / `pull` / `push` / sync | `sd pull -e` / `sd pull` / `sd push [-n] [-s <oid>] [-e <oid\|none>] [-b <remote>/<branch>] [-E <id>]` / `sd sync`. Pass the `pushEndpointId` from `sd push -n` or live `sd history -u` to `-E` to require the inspected destination. |
| `git merge <branch>` | `sd merge <stream>` / `sd merge ancestry -d "..." <remote>/<branch>` |
| `git stash` / `stash pop` | `sd shelf save [cl]` / `sd shelf restore [id]` |
| `git log` / `show` / `diff` / `blame` | `sd history [-m <count>]` or `sd history -u [-r/-l/-b/-T/-0] [paths...]` for outgoing history. Use `sd history -u -B -t` for either branch state without destination inference. `sd history -u -x` requires a new branch. / `sd describe` / `sd diff [-v stat\|patch\|full]` / `sd filelog` / `sd annotate` / `sd print` |
| `git ls-files <pattern>` | `sd files [patterns...]` or `sd files -s <paths...>` (or `-T <file>`) for batch status. Compare with `-u` for fetch. Use `sd files -s -p -B -T <file>` for bound publication checks. Add `-H` for outgoing commits from the same read. |
| `git tag` | `sd label [-d "<msg>"] <name>` / `sd labels` |
| `git rev-parse` | `sd status` (`head`, `branch`, `repoRoot`) / `sd describe <ref>` |

## Route to specialized references

Load the reference that matches the task before running multi-step commands:

| Need | Reference | Covers |
| --- | --- | --- |
| Pending work, commits, undo-commit, tags | [Changelists, chunks, and commits](references/changelists-and-commits.md) | `opened`, `change`, `assign`, `move`, `remove`, `chunk`, `chunks`, `submit`, `unsubmit`, `reword`, `revert`, `rewind`, `clean`, `label`, `labels`, path selectors, freezing verified work |
| Repo setup, streams, remote sync | [Streams, adoption, and remote sync](references/streams-and-sync.md) | `init`, `clone`, `connect`, `uninit`, `stream` (`create`/`switch`/`delete`/`bind`/`unbind`/`compact`), `pull` (`-e`/`-f`/`-n`/`-k`/`-M`), `push` (`-n`/`-f`/`-t`/`-s`/`-e`/`-b`/`-E`), guarded `submit -p`, `sync` (`-n`/`-M`/`-f`/`-k`), `repair` |
| "Merge", "get latest", or pull with uncommitted work | [Update from the remote](references/update-from-remote.md) | shelve, `pull`, restore, resolve, verify, clean up |
| Folding streams or recording ancestry | [Merging streams](references/merge.md) | `merge <stream>`, `merge -f`, `merge ancestry`, `merge continue`, `merge abort` |
| Resolving conflicts in any transaction | [Conflict workflow](references/conflict-workflow.md) | `conflicts`, `resolve` (`-r mine\|other\|base`/`-l`), `continue`, `abort`, transaction matrix |
| Isolated worktrees & PR-backed sidequests | [Sidequest workflows](references/sidequest/README.md) | All 15 `sidequest` verbs → [start](references/sidequest/start.md), [finish](references/sidequest/finish.md), [target-pull](references/sidequest/target-pull.md) |
| Portable checkpoints, rewinds, shelves | [Packs and shelves](references/packs-and-shelves.md) | `pack -u [-r <rev>] -o <external.dpk>` (unpushed and working changes), `pack` (`-s`/`-p`/`-i`/`-v`), `apply` (`-c`/`-f`/`-n`/`-d`), step rewind loop, `shelf` (`save`/`list`/`show`/`restore`/`delete`) |
| Read-only history, diffs, blame, viewers | [Inspecting history](references/history-inspection.md) | `status`, `history`, `describe`, `diff` (`-c`/`-r`/`-t`/`-s`/`-p`/`-v`), `files`, `print`, `filelog` (`-s`/`-l`), `annotate`, `materialize`, `tdiff`, `vdiff` |
| Command timeline & snapshot undo/redo | [Journal, undo, and redo](references/journal-and-undo.md) | `journal` (`undoable`/`redoable`/detail), `undo`, `redo`, undo retention hygiene |
| Stale markers, health, archives, hooks | [Recovery cookbook](references/recovery.md) | `recovery` (`scan`/`fix`/`export`/`import`), `doctor [fix]`, `repair`, `hooks`, `report` |
| Settings, interlock, perf, self-update | [Config and diagnostics](references/config-and-diagnostics.md) | `config` (keys, `repo-defaults`, `migrate`), `hooks`, `dev git-interlock`, `dev perf` & `-z`, `report`, `update`, `schema`, `help`, `-g <key>=<value>` |

## Authoritative surface discovery

When unsure of a command path, flag, or JSON field, trust the binary over any
cheat sheet:

```text
sd schema -s                # compact list of all commands and version
sd schema <command...>      # exact flags and JSON schema for specific command(s)
sd help <command>           # human-readable usage for one command
```

