# Git coverage: what sd covers, and when to drop to git

`soda` is an agent-first overlay on git. The intent is that you live in `sd` for
the day-to-day version-control loop and reach for raw `git` only where this doc
says to. This is the inverse of [`ROADMAP.md`](../ROADMAP.md): the roadmap lists every
`sd` command and its status; this file starts from the git workflow you already
know and tells you the `sd` way, how complete it is, and where the seams are.

`sd` wraps git, but an sd-powered repo installs managed local hooks that block
raw `git commit` and `git push` with errors pointing to `sd submit` and
`sd push`. Read-only Git inspection and the raw bypasses below still work.
`sd doctor` compares the managed `.sd/` metadata with the live Git repo state,
including the repo path, origin URL, first commit, stream identity, and hook
path. When stale `.sd` metadata drifts from live Git, `sd doctor --fix` repairs
the safe metadata drift that would otherwise make `sd push` disagree with
`sd status`. Run `sd uninit` to remove the managed hooks and repo `.sd/`
workspace when you want the checkout to return to plain Git.

## Legend

- ✅ **sd verb** — a first-class `sd` command covers this git workflow. Use it.
- 🟡 **partial** — `sd` covers the common case; the noted gap falls back to git.
- 🔁 **raw git** — no `sd` verb by design or not yet; run plain `git`. This is an
  expected, supported bypass.
- ⛔ **out of scope** — delegated to the git host; see the roadmap's ⛔ sections.
- ✨ **soda-native** — a capability git has no concept for. No git command maps
  here; this is why `sd` exists.

Some rows are conceptual workflow mappings, not exact git-semantic equivalents.
Where the semantics differ (for example `sd shelf save` leaves the workspace intact,
unlike `git stash`), the row is marked 🟡 and the gap is spelled out.

Output is JSON only — there is no human or tagged format. The single exception
is `sd help` / `--help` usage text.

---

## Get a repo

You can start a repo with `sd clone` or `sd init` directly. Existing raw-Git
working trees can still be adopted with `sd init` when you want soda's managed
workspace.

| You know (git) | sd | Coverage |
| --- | --- | --- |
| `git clone <url>` | `sd clone <url>` | ✅ `sd clone` uses the remote's humanish repository name when you omit a target directory, then adopts the fresh clone as its final step so the new checkout is immediately soda-ready. |
| `git init` | `sd init [path]` | ✅ Initializes the Git repo through soda. Existing raw-Git repos are bootstrapped on first `sd` use. |
| `git config user.email …` | `git config …` | 🔁 raw git. `sd` reads your local git identity. |
| `git remote add …` | `git remote add …` | 🔁 raw git. |

## The daily edit loop (working tree to commit)

This is the loop `sd` is built for. The one conceptual shift: in git you `add`
files to a single index, then `commit`. In `sd` there is no mark-for-edit step —
your working-tree edits are **auto-discovered** into the `default` **changelist**
at the start of every command, and you **submit** that changelist. Group changes
into named changelists with `sd assign` when you want more than one in flight.

| You know (git) | sd | Coverage |
| --- | --- | --- |
| `git status` | `sd status` | ✅ Branch, upstream divergence, and opened files grouped by changelist. |
| `git remote get-url origin` | `sd status` | ✅ `data.summary.remoteUrl` carries the raw origin URL and `data.summary.repository` the normalized `owner/name`; both are `null` when no remote is configured. |
| `git add <f>` (stage an edit) | (just edit the file) | ✅ Auto-discovered into the `default` changelist on the next `sd` command. No mark step. |
| `git add <new-file>` | (just create the file) | ✅ Auto-discovered as an add. |
| `git rm <f>` | (just delete the file) | ✅ Auto-discovered as a delete; `sd submit` lands the removal. |
| `git mv <a> <b>` | (rename on disk) | 🟡 Auto-discovered as a delete of `<a>` plus an add of `<b>`; no dedicated rename verb. |
| `git restore <f>` / `git checkout -- <f>` | `sd rewind <pathspec>` | ✅ Byte-exact restore from the have-revision (HEAD) or from a past `@<rev>`; supports files, `./...`, directories, and globs. |
| `git reset <f>` (unstage, keep edits) | `sd assign -c <other-cl> <f>` | 🟡 `sd` has no unstaged tier; move the file to a different pending CL, or `sd revert` to drop the edit entirely. |
| `git diff` | `sd diff` | ✅ Opened-file diff, grouped by changelist. Each JSON record carries `path`, `action`, `cl`, `oldPath`, `newPath`, `format`, `additions`, `deletions`, and chunk-only `diff` text, so an agent reads the structured answer instead of parsing text. No `-du` / `-dn` / `-dc` format switches by design; the structured record replaces them. |
| `git diff --name-only` | `sd diff` (read the `path` fields) | ✅ The `path` of each record is the changed-file list; no separate flag. |
| `git diff --numstat` | `sd diff` (read `additions` / `deletions`) | ✅ Per-file added and deleted line counts are fields on each record. |
| `git commit -m "…"` | `sd submit -d "…"` | ✅ Commits the opened changelist with a compare-and-swap HEAD advance. Raw `git commit` is blocked by the managed interlock in sd-powered repos. |
| `git commit --amend` | `git commit --amend` | 🔁 raw git. |
| `git add -p` (hunk staging) | `sd chunk -c <cl> <file>:<a>-<b>` | ✅ Assign a file's changed lines (a chunk) to a changelist. A superset of git's single-index hunk staging: the same file's chunks can live in several pending CLs at once. Content-anchored, so ownership survives line shifts. Read current ownership with `sd chunks` (see [`DIFF.md`](./DIFF.md)). |

## Staging model: the index vs changelists ✨

git gives you **one** index: a single staging area shared by the whole working
tree. `sd` gives you **named changelists** — think of them as a multi-level
stage. Every opened file belongs to exactly one pending changelist, and you can
build several independent changelists at once, then pack, submit, or revert each
on its own.

| Goal | sd |
| --- | --- |
| Put this step's files in their own changelist | `sd assign -c step-1 <f>` |
| Split one file's changes across changelists | `sd chunk -c <cl> <file>:<a>-<b>` |
| Read which chunk belongs to which changelist | `sd chunks [<file>]` |
| List what is open, by changelist | `sd opened -a` (or `sd status`) |
| Move files between changelists | `sd assign -c <cl> <files…>` |
| Drop just one changelist's edits | `sd revert -c <cl> -a` |
| Land just one changelist | `sd submit -c <cl> -d "…"` |
| Create / edit / delete a changelist shell | `sd change` |

git's single index cannot hold two independent in-progress stages at once; `sd`
changelists are exactly that. See [`AGENTIC.md`](./AGENTIC.md) for the
one-changelist-per-step workflow this enables.

## Branches and switching

| You know (git) | sd | Coverage |
| --- | --- | --- |
| `git branch` | raw `git branch` | 🔁 raw git. Branches are an explicit interop concern; the everyday loop stays on streams. |
| `git switch <b>` / `git checkout <b>` | raw `git switch` / `git checkout` | 🔁 raw git. |
| `git switch -c <b>` | raw `git switch -c <b>` | 🔁 raw git. |
| `git branch -d <b>` | raw `git branch -d <b>` | 🔁 raw git. |
| `git merge <b>` | `git merge <b>` | 🔁 raw git for arbitrary branches. Merging a standalone git branch into HEAD stays git's job; soda's reconciler unions inbound divergence on pull/sync. |
| `git merge <feature>` (a local line of work) | `sd merge <stream>` | ✅ Merge one local stream into the current one with no remote round-trip: records a union merge + `MergeTransaction`, leaves the source untouched, finalize builds a 2-parent commit. |
| `git rebase` | `git rebase` | 🔁 raw git. |
| `git cherry-pick` | `git cherry-pick` | 🔁 raw git. |

## Sync with the remote

`sd` folds `git fetch` into its reconcile verbs and adds an append-only union
that git's working-tree merge cannot express without false conflicts.

| You know (git) | sd | Coverage |
| --- | --- | --- |
| `git fetch` | folded into `sd pull` / `sd sync` | 🟡 No fetch-only verb. The fetch is folded into the reconcile verbs: `sd pull` fetches then fast-forwards the workspace; `sd sync` fetches then publishes. For a pure fetch that touches nothing else, run `git fetch`. |
| `git pull` (catch up / reconcile) | `sd pull` | ✅ Union append-only and disjoint-path divergence, fast-forward the workspace, no push. Reports local commits ahead for `sd push` to land. |
| `git push` (publish) | `sd push` | ✅ Plain fast-forward publish. Fails loudly when the upstream advanced, telling you to `sd pull` or `sd sync` first. Raw `git push` is blocked by the managed interlock in sd-powered repos. |
| `git pull && git push` (sync a shared branch) | `sd sync` | ✅ The super-set: pull then push in one step, with a contention-retried compare-and-swap. |

The union is the point. When several agents or machines append to the same file
on the same branch (the eidos `REPO_NOT_READY` race), git pull/push reports a
textual conflict and stalls. `sd pull` / `sd sync` union any file whose merge
base is a byte-prefix of both sides, so every appended line from both sides
survives, and abort loudly and change nothing on a true same-path conflict.

## Move the workspace to a past revision

git lets you check out a commit (detaching HEAD) or one path at an older
revision. The current model does not expose a `sd goto` verb; use `sd rewind`
pathspecs with an optional `@<rev>` to materialize a whole-tree or partial tree at
an earlier revision. Both forms accept any git rev and the `YYYY/MM/DD` date form.

| You know (git) | sd | Coverage |
| --- | --- | --- |
| `git checkout <rev>` (detached) | `sd rewind ./...@<rev>` | ✅ Materializes the whole tree at `<rev>` into the current worktree without switching streams. `<rev>` is any sha, short sha, branch, tag, or `HEAD~N`. |
| `git checkout <rev> -- <path>` | `sd rewind <pathspec>[@<rev>]` | ✅ Restores one or more files, `./...`, directories, or globs at `<rev>`; HEAD is not moved. |
| Time-based checkout | `sd rewind ./...@<YYYY/MM/DD>` | ✅ Materializes the tree at or before that date into the current worktree. |
| `git switch <branch>` (reattach) | raw `git switch` / `git checkout` | 🔁 raw git. |

`sd rewind` is the dedicated history-navigation verb for path-level rewinds; `sd sync`
no longer carries any revspec form. See the design note at the end of this file.

## History and inspection

| You know (git) | sd | Coverage |
| --- | --- | --- |
| `git log` | `sd history` | ✅ Submitted changelists are identified by commit sha in the stream-first history view. |
| `git show <commit>` | `sd describe <cl>` | ✅ Full description and file list of a changelist. |
| `git show <rev>:<path>` | `sd print <path>@<rev>` | ✅ Prints a path at any git revision (sha, branch, tag, `HEAD~N`, or `YYYY/MM/DD` date). Bare `sd print <path>` reads HEAD. |
| `git log -- <path>` | `sd filelog <path>` | ✅ Per-file revision history. |
| `git ls-files` / `ls-tree` | `sd files <pattern>[@<rev>]` | ✅ Globs a tree by pattern (`...`, `*`, `?`); `@<rev>` lists at any revision instead of HEAD. |
| `git blame` | `git blame` | 🔁 raw git. |
| `git grep` | `git grep` | 🔁 raw git. |
| `git bisect` | `git bisect` | 🔁 raw git. |
| `git reflog` | `git reflog` | 🔁 raw git. |

## Undo, rewind, and stash

| You know (git) | sd | Coverage |
| --- | --- | --- |
| `git revert <commit>` | `sd revert <change>` | ✅ Reverses a submitted change into a new pending CL (no merge commit). |
| `git restore <f>` / `git checkout -- <f>` | `sd rewind <pathspec>` | ✅ |
| `git reset --hard` | `git reset --hard` | 🔁 raw git. Destructive ref/worktree rewrites are left to git on purpose. |
| `git stash` | `sd shelf save <cl>` | 🟡 Snapshots a changelist's files into a shelf but leaves the workspace intact and drains the pending CL after the shelf is written. For git-stash semantics (snapshot then clean the workspace) run `sd shelf save <cl>` then `sd revert -c <cl> -a`. |
| `git stash pop` | `sd shelf restore <cl> -c <target>` | 🟡 Restores the shelved files but keeps the shelf, so it matches `git stash apply`, not `pop`. To drop the shelf afterward run `sd shelf delete <cl>`. |
| `git clean -fdx` | `git clean -fdx` | 🔁 raw git. |
| Checkpoint / rewind a work step | `sd pack` / `sd apply` | ✨ soda-native. A `.dpk` snapshots a changelist outside the branch, so rewinding never rewrites git history. See [`AGENTIC.md`](./AGENTIC.md) and [`PACK-FORMAT.md`](./PACK-FORMAT.md). |

Phase 2 contract: `sd undo` and `sd redo` restore snapshot-backed sd operation
state for captured local sd operations by exact journal event ID. The journal
remains the forensic timeline, and the undo snapshots are local workspace
recovery data, not remote backup. They cannot recover missing git objects,
cannot undo external non-sd edits made after an operation, do not use
`outputPreview` as state, and do not turn stack-management or read-only commands
into undoable operations.

## Undo/redo coverage classification

`sd` commands also have an undo/redo coverage classification in
`test/fixtures/undoRedoCoverage.ts`: `cycle-covered`,
`read-preserves-redo`, `explicit-exception`, or `exempt`. The guard in
`test/unit/undo-redo-coverage.test.ts` enforces that manifest. Commands that
cannot or should not participate in an undo/redo cycle are named explicitly in
that manifest (for example network `pull`/`push`/`sync`, bootstrap
`init`/`connect`/`clone`, sidequest orchestration, merge-conflict
`resolve`/`continue`/`abort`, recovery tooling, configuration edits, and
artifact `pack`/`apply`) rather than being hidden behind a generic coverage-gap
label.

## Tags

| You know (git) | sd | Coverage |
| --- | --- | --- |
| `git tag <name>` | `sd label <name>` | ✅ Lightweight or annotated (`-t <msg>`) git tag. |
| `git tag -d <name>` | `sd label -o <name>` | ✅ |
| `git tag -l <pattern>` | `sd labels [<pattern>]` | ✅ |

## soda-native superpowers ✨

No git command maps here. These are the soda-native capabilities that justify
the wrapper:

- **Changelists, down to the chunk** — a multi-level stage. Build several
  independent pending changes at once, splitting even a single file's changed
  lines across changelists with `sd chunk`; submit, pack, or revert each alone.
- **DPK packs** — portable, out-of-branch snapshots of a changelist. Checkpoint
  a step, rewind to it, or ship it to another machine without touching git
  history. Archive validation is tested against soda's package contract.
- **Append-only divergence union** — `sd pull` / `sd sync` converge concurrent
  appends to the same file with zero loss, removing the merge friction that
  stalls shared append-only stores.

## Out of scope (delegated to the git host) ⛔

`sd` deliberately does not cover identity, access control, work-item tracking,
review, or server administration. These belong to the git host (GitHub, ADO,
etc.). The roadmap enumerates the specific host-level verbs (`user`, `group`,
`protect`, `login`, `job`, `review`, `lock`, `counter`, `triggers`, `verify`,
`obliterate`, `export`, client views, workspace GC) under its ⛔ sections.

## The raw-git bypass list

These git workflows have no `sd` verb. Run them with plain `git`; the `sd`
workspace metadata is unaffected. None of these are planned as `sd` surfaces
except where the roadmap marks them ❌ (planned) rather than a permanent bypass.

`git clone` · `git config` · `git remote` · `git commit --amend` ·
`git add -p` · `git merge` · `git rebase` · `git cherry-pick` · `git reset` ·
`git clean` · `git blame` · `git grep` · `git bisect` · `git reflog` ·
`git worktree` · `git sparse-checkout` · `git submodule` · `git lfs` ·
`git filter-repo` · `git gc`

The rule of thumb: if it rewrites history, manages identity, or is a niche
inspection tool, it stays in git. Everything in the daily author loop is `sd`.

---

## Design note: `sd sync` is reconcile-only

`sd sync` used to mean two unrelated things — reconcile-and-publish, and
"materialize an old tree" (`sd sync @<rev>`, `sd sync <path>@<rev>`).
That overload is gone. Each verb now means exactly one thing:

- **`sd sync`** — reconcile inbound and publish the current branch (pull + push).
  It takes no path or revision arguments; passing one errors and points at the
  verb below.
- **`sd rewind <pathspec>[@<rev>]`** — restore one or more paths to the current
  worktree from HEAD or an earlier revision. Pathspecs may be files, `./...`,
  directories, or globs; `@<rev>` defaults to `HEAD`.

`sd rewind` accepts any git rev (sha, short sha, branch, tag, `HEAD~N`) and the
`YYYY/MM/DD` date form, and supports `-n` (preview) and `-f` (act with opened
files).
