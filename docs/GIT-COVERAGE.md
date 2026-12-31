# Git coverage: what sd covers, and when to drop to git

`soda` is an agent-first overlay on git. The intent is that you live in `sd` for
the day-to-day version-control loop and reach for raw `git` only where this doc
says to. This file starts from the git workflow you already know and tells you
the `sd` way, how complete it is, and where the seams are.

`sd` wraps git, but an sd-powered repo installs managed local hooks that block
raw `git commit` and `git push` with errors pointing to `sd submit` and
`sd push`. Read-only Git inspection and the raw bypasses below still work.
`sd doctor` compares the managed `.sd/` metadata with the live Git repo state,
including the repo path, origin URL, first commit, stream identity, and hook
path. When stale `.sd` metadata drifts from live Git, `sd doctor fix` repairs
the safe metadata drift that would otherwise make `sd push` disagree with
`sd status`. Run `sd uninit` to remove the managed hooks and repo `.sd/`
workspace when you want the checkout to return to plain Git.

Native HTTPS fetch and push use the configured Git credential helper. On Windows,
if WinHTTP cannot parse an enterprise authentication challenge, soda makes one
authenticated compatibility request using credentials from that same provider.
This path requires a remote URL without a username or password. The credentials
stay in an operation-scoped Basic authentication header, not in the remote URL
or configuration. Soda does not disable TLS verification for this request. The
authenticated compatibility request refuses redirects, including redirects to
another host. Use the final HTTPS remote URL if the server redirects. Missing or
rejected credentials remain errors.

The hooks relationship is a coexistence model rather than a hard replacement.
soda installs a managed dispatcher under `.sd/git-hooks` and points
`core.hooksPath` at that dispatcher. Original hook files stay in place. The
dispatcher records their directory and runs them when a trusted soda Git call
allows it. Adoption is automatic on the next `sd` command that builds context.
A stolen `core.hooksPath` stays visible on `sd doctor` and `sd hooks status`
(`hooks-path-contention`) until that next command re-points it. See
[`docs/GIT-INTERLOCK.md`](./GIT-INTERLOCK.md) for coexistence, doctor copy,
and the restore/retain policy around `sd uninit`.

## Legend

- ✅ **sd verb** — a first-class `sd` command covers this git workflow. Use it.
- 🟡 **partial** — `sd` covers the common case; the noted gap falls back to git.
- 🔁 **raw git** — no `sd` verb by design or not yet; run plain `git`. This is an
  expected, supported bypass.
- ⛔ **out of scope** — delegated to the git host.
- ✨ **soda-native** — a capability git has no concept for. No git command maps
  here; this is why `sd` exists.

Some rows are conceptual workflow mappings, not exact git-semantic equivalents.
Where the semantics differ from the git command, the row is marked 🟡 and the
gap is spelled out.

Output is JSON only — there is no human or tagged format. The single exception
is `sd help` / `-h` usage text.

---

## Command coverage matrix

This table tracks the `gitEquivalence` entries in
[`src/command_contract_catalog.json`](../src/command_contract_catalog.json),
which is verified against `src/schema_catalog.json` by
`cargo xtask check-catalogs`. It is the machine-checked index of the git->sd
mapping; the prose sections below add workflow detail. Keep the table below in
parity with `src/command_contract_catalog.json` and `sd schema`.

<!-- BEGIN GENERATED git-coverage -->
<!-- Generated from the Rust command contract catalog. Keep this region in parity with sd schema. -->

| Git command | Intent | sd surface | Coverage |
| --- | --- | --- | --- |
| `git blame` | Attribute each line of a file to the commit that last changed it. | `sd annotate` | ✅ full |
| `git blame <rev> -- <path>` | Blame a file as of a specific revision. | `sd annotate <path>@<rev>` | ✅ full |
| `git branch` | List the working lines of development and see which one is current. | `sd stream` | ✅ full |
| `git branch -d <b>` | Delete a named line of development. | `sd stream delete <name>` | ✅ full |
| `git checkout <b>` | Switch to an existing named line of development (legacy spelling). | `sd stream switch <name>` | ✅ full |
| `git clean -fd` | Remove untracked files and directories from the working tree. | `sd clean` | ✅ full |
| `git clean -fdx` | Also remove ignored files and directories. | `sd clean -x` | ✅ full |
| `git diff` | Inspect working-tree changes as a structured per-file record. | `sd diff` | ✅ full |
| `git diff <a> <b>` | Diff the committed delta between two revisions. | `sd diff -r <a> -t <b>` | ✅ full |
| `git diff <a>..<b>` | Diff the committed delta across a revision range. | `sd diff -r <a> -t <b>` | ✅ full |
| `git fetch` | Update remote-tracking refs without changing HEAD or the working tree. | `sd pull -e` | ✅ full |
| `git log` | Read commit history for the current stream. | `sd history` | ✅ full |
| `git log -L <start>,<end>:<path>` | Trace how an evolving line range changed across revisions. | `sd filelog -l <start>,<end> <path>` | ✅ full |
| `git log -S <text> -- <path>` | Find file revisions where a literal text occurrence count changes. | `sd filelog -s <text> <path>` | ✅ full |
| `git mv <source> <destination>` | Move or rename files or directories across disk and pending state, including case-only renames. | `sd move <source...> <destination>` | ✅ full |
| `git rm -- <path...>` | Remove clean regular tracked files; Soda does not stage or submit immediately. | `sd remove <path...>` | 🟡 partial |
| `git rm --cached -- <path...>` | Keep local bytes while removing tracked state, with an existing ignore rule required. | `sd remove -u <path...>` | 🟡 partial |
| `git reset HEAD^` | Move a clean, unpublished, single-parent local tip to its parent while preserving its tree delta as pending work; dirty trees, merges, published tips, and unknown publication state are refused. | `sd unsubmit` | 🟡 partial |
| `git rev-parse --abbrev-ref HEAD` | Read the current branch name via data.summary.branch. | `sd status` | ✅ full |
| `git rev-parse --show-toplevel` | Find the repository root path via data.summary.repoRoot. | `sd status` | ✅ full |
| `git rev-parse <ref>` | Resolve any revision (branch, tag, HEAD~n, short sha) to a full commit sha. | `sd describe <rev>` | ✅ full |
| `git rev-parse HEAD` | Resolve the current commit to a full sha via data.summary.head. | `sd status` | ✅ full |
| `git status` | See the current branch, upstream divergence, and changed files. | `sd status` | ✅ full |
| `git switch -c <b>` | Create a named line of development and switch onto it. | `sd stream create <name>` | ✅ full |
| `git switch <b>` | Switch to an existing named line of development. | `sd stream switch <name>` | ✅ full |
| `unpushed tip-tree collapse` | Collapse unpushed commits onto a verified base while keeping the tip tree and writing a recovery ref. | `sd stream compact` | ✨ soda-native |
<!-- END GENERATED git-coverage -->

---

## Unsubmit coverage

The generated `git reset HEAD^` row covers the focused single-tip compatibility
case: use plain `sd unsubmit` for the current unpublished single-parent tip.
For a consecutive unpublished range, use `sd unsubmit -a [-n]`. Range mode
refreshes the authoritative upstream and derives its merge base with HEAD. This
allows local commits to be taken back after the upstream advances. It accepts no
positional base or long alias, supports merge-containing ranges, proves every
removed commit is unpublished, and preserves the aggregate base-to-tip tree
delta. `-n` is preview-only and requires `-a`; an empty aggregate delta creates
no changelist. This is a focused unpublished-history recovery flow, not
arbitrary base selection or upstream integration.

### Unsubmit preview and mutation boundary

`sd unsubmit -a -n` is a read-only check. The JSON may include
`previewBlockers`, which reports a condition that would prevent the real
history rewrite. Preview success means only that the candidate was calculated;
it does not mean actual unsubmit can proceed. Index-only staged data is
preserved, not cleared, and keeps the mutation blocked. Therefore, actual
unsubmit remains blocked until the reported blocker is resolved.

---

## Get a repo

You can start a repo with `sd clone` or `sd init` directly. Existing raw-Git
working trees can still be adopted with `sd init` when you want soda's managed
workspace.

| You know (git) | sd | Coverage |
| --- | --- | --- |
| `git clone <url>` | `sd clone <url>` | ✅ `sd clone` uses the remote's humanish repository name when you omit a target directory, then adopts the fresh clone as its final step so the new checkout is immediately soda-ready. |
| `git clone -b <branch> <url>` | `sd clone -b <branch> <url>` | ✅ Starts on the selected branch and binds the default stream to it. Omitting `-b` keeps the remote-default behavior. |
| `git clone --depth <n> <url>` | `sd clone -m <n> <url>` | ✅ Creates a shallow clone truncated to the last `<n>` commits on smart network remotes. |
| `git init` | `sd init [path]` | ✅ soda always initializes git in place, so the git directory is always `<repo>/.git` and the workspace always `<repo>/.sd`, even when the target directory already contains files. Existing raw-Git repos are bootstrapped on first `sd` use. |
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
| `git status` | `sd status` | ✅ Attached branch, Soda-bound upstream divergence, and opened files grouped by changelist. Un-adopted repositories use Git `@{u}`. |
| `git remote get-url origin` | `sd status` | ✅ `data.summary.remoteUrl` carries the raw origin URL and `data.summary.repository` the normalized `owner/name`; both are `null` when no remote is configured. |
| `git add <f>` (stage an edit) | (just edit the file) | ✅ Auto-discovered into the `default` changelist on the next `sd` command. No mark step. |
| `git add <new-file>` | (just create the file) | ✅ Auto-discovered as an add. |
| `git rm <f>` | `sd remove <path...>` | 🟡 Removes clean regular tracked files (or recursive `dir/` / `dir/...` selectors) from disk and opens pending deletes without immediate commit (`-n` dry-run, `-c <cl>` target CL). Plain disk deletion also remains auto-discovered. |
| `git rm --cached <f>` | `sd remove -u <path...>` | 🟡 Keeps local bytes on disk while opening a pending keep-local delete (`keepLocal: true`). Requires an existing `.gitignore` / ignore rule, stages no Git change, and untracks the path on `sd submit`. |
| `git mv <a> <b>` | `sd move <a> <b>` | ✅ Moves files or directories across disk and Soda pending state (`-f` overwrite, `-n` dry-run, `-c <cl>` target CL), preserves changelist and chunk ownership, handles case-only renames on Windows/macOS cleanly, and supports `sd undo`/`sd redo`/`sd revert`. |
| `git restore <f>` / `git checkout -- <f>` | `sd rewind <pathspec>` | ✅ Byte-exact restore from the have-revision (HEAD) or from a past `@<rev>`; supports files, `./...`, directories, and globs. |
| `git reset <f>` (unstage, keep edits) | `sd assign -c <other-cl> <f>` | 🟡 `sd` has no unstaged tier; move the file to a different pending CL, or `sd revert` to drop the edit entirely. |
| `git diff` | `sd diff` | ✅ Opened-file diff, grouped by changelist. Each JSON record carries `path`, `action`, `cl`, `oldPath`, `newPath`, `format`, `additions`, `deletions`, and chunk-only `diff` text, so an agent reads the structured answer instead of parsing text. No `-du` / `-dn` / `-dc` format switches by design; the structured record replaces them. |
| `git diff --name-only` | `sd diff` (read the `path` fields) | ✅ The `path` of each record is the changed-file list; no separate flag. |
| `git diff --numstat` | `sd diff` (read `additions` / `deletions`) | ✅ Per-file added and deleted line counts are fields on each record. |
| `git commit -m "…"` | `sd submit -d "…"` | ✅ Commits the opened changelist with a compare-and-swap HEAD advance. Raw `git commit` is blocked by the managed interlock in sd-powered repos. |
| `git commit --amend` (reword HEAD message) | `sd reword -d "…"` | ✅ Rewords the current HEAD commit message; use `sd reword -c <cl> -d "…"` for a pending changelist description. Amending committed file content is not covered; open a new changelist instead. |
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
| `git branch` | `sd stream` | ✅ Lists soda-owned lines of work and marks the current one. Raw `git branch` stays available for genuine git-branch interop. |
| `git switch <b>` / `git checkout <b>` | `sd stream switch <name>` | ✅ Switches to an existing named line of work. |
| `git switch -c <b>` | `sd stream create <name>` | ✅ Creates a named line of work and switches onto it; fails if the stream already exists. |
| `git branch -d <b>` | `sd stream delete <name>` | ✅ Deletes a named line of work. |
| `git merge <b>` | `git merge <b>` | 🔁 raw git for arbitrary branches. Merging a standalone git branch into HEAD stays git's job; soda's reconciler unions inbound divergence on pull/sync. |
| `git merge <feature>` (a local line of work) | `sd merge <stream>` | ✅ Merge one local stream into the current one with no remote round-trip: records a union merge + `MergeTransaction`, leaves the source untouched, finalize builds a 2-parent commit. |
| `git rebase` | `git rebase` | 🔁 raw git. |
| `git cherry-pick` | `git cherry-pick` | 🔁 raw git. |

## Sync with the remote

`sd` exposes a fetch-only reconcile step (`sd pull -e`), folds the
fetch into its full reconcile verbs, and adds an append-only union that git's
working-tree merge cannot express without false conflicts.

| You know (git) | sd | Coverage |
| --- | --- | --- |
| `git fetch` | `sd pull -e` | ✅ Updates remote-tracking refs only, leaving HEAD and the working tree untouched. Plain `sd pull` / `sd sync` still fold the fetch into their reconcile step. |
| `git pull --rebase` | `sd pull` | ✅ On the default stream, replays unpublished local commits on the remote tip. Refuses published, merge, empty, and signed commits, and conflicts. |
| `git pull` (catch up / reconcile) | `sd pull -M merge` | ✅ Union append-only and disjoint-path divergence, fast-forward the workspace, no push. `pull.integrationMode` sets the default. Reports local commits ahead for `sd push` to land. |
| `git fetch` then `git reset --hard @{u}` | `sd pull -f` | ✅ Backs up local commits, staged and unstaged content, untracked files, and pending metadata before taking the exact bound remote tip. Recover with the returned `sd recovery import -i <backup>` command in the same repository and worktree. |
| `git push` (publish) | `sd push` | ✅ Fast-forward publish for an unrewritten stream. `-e <oid\|none>` checks the remote tip. `-b <remote>/<branch>` checks the binding. `-E <id>` checks the Git push address against `pushEndpointId` from `sd push -n` or live `sd history -u`. It blocks HTTP(S) redirects to another host, not changes of path or port on the same host. The same guards apply to `sd submit -p`. Raw `git push` is blocked by the managed interlock in sd-powered repos. |
| `git push --force-with-lease` | `sd push -f` | ✅ Permits a deliberate history rewrite with a freshly fetched remote-tip lease. Remote movement or concurrent branch creation stops publication. |
| `git pull && git push` (sync a shared branch) | `sd sync` | ✅ Reconciles and publishes the attached default stream in one step. It rebases by default; `-M merge` merges. The push never replaces the work of another writer. |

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
| `git log -S <text> -- <path>` | `sd filelog -s <text> <path>` | ✅ Case-sensitive literal occurrence-count changes with filelog rename following. |
| `git log -L <start>,<end>:<path>` | `sd filelog -l <start>,<end> <path>` | ✅ Native Git evolving-range history as structured commit metadata plus focused patches. |
| `git ls-files` / `ls-tree` | `sd files <pattern>[@<rev>]` | ✅ Globs a tree by pattern (`...`, `*`, `?`); `@<rev>` lists at any revision instead of HEAD. |
| `git blame` | `sd annotate` | ✅ Attributes each line to the commit that last changed it; `sd annotate <path>@<rev>` blames as of a revision. |
| `git grep` | `git grep` | 🔁 raw git. |
| `git bisect` | `git bisect` | 🔁 raw git. |
| `git reflog` | `git reflog` | 🔁 raw git. |

## Undo, rewind, and stash

| You know (git) | sd | Coverage |
| --- | --- | --- |
| `git revert <commit>` | `sd revert <change>` | ✅ Reverses a submitted change into a new pending CL (no merge commit). |
| `git restore <f>` / `git checkout -- <f>` | `sd rewind <pathspec>` | ✅ |
| `git reset --hard` | `git reset --hard` | 🔁 raw git. Destructive ref/worktree rewrites are left to git on purpose. |
| unpushed history collapse (tip tree kept) | `sd stream compact` | ✨ soda-native. Collapses `base..HEAD` onto one commit with the current tip tree, writes a recovery ref, and reports oversized blobs in the ahead range. Opt-in with required `-d`; not a path-preserving filter-repo. |
| `git stash` | `sd shelf save [cl]` | ✅ One-way transform: archives the changelist's files into a shelf, then restores the working tree to have-rev and drains the pending CL, so the workspace is left clean like `git stash`. Prints an immutable shelf id (`s-…`) to address the shelf later. Omitted `cl` uses the non-empty default changelist, else the sole non-empty pending changelist; multiple non-empty CLs refuse with candidates. |
| `git stash pop` | `sd shelf restore [id] [-c <target>] [-n] [-d <text>] [-f]` | ✅ Restores the shelf by id and pops it (the shelf is consumed once the content is safely reopened), matching `git stash pop`. Omitted `id` uses the sole shelf when exactly one exists; zero or multiple shelves refuse with candidates. Shelved WIP is 3-way merged onto current HEAD (base=orig at save) so a moved base does not resurrect removed lines; a rename stays a rename; conflicts land as durable carry conflicts. Pass `-p` to apply without consuming, matching `git stash apply`. `-n`/`-d` preview the merge plan; `-f` takes shelved WIP whole-file instead of merging. |
| `git clean -fdx` | `sd clean -x` | ✅ Removes untracked and ignored files and empty directories, reporting `planned`, `plannedDirs`, `removed`, and `removedDirs`; a recovery `.dpk` is written first for files and `sd clean -n` previews. Plain `sd clean` skips ignored paths. |
| Checkpoint / rewind a work step | `sd pack` / `sd apply` | ✨ soda-native. A `.dpk` snapshots a changelist outside the branch, so rewinding never rewrites git history. See [`AGENTIC.md`](./AGENTIC.md) and [`PACK-FORMAT.md`](./PACK-FORMAT.md). |

`sd undo` and `sd redo` restore snapshot-backed sd operation state for captured
local sd operations by exact journal event ID. The journal
remains the forensic timeline, and the undo snapshots are local workspace
recovery data, not remote backup. They cannot recover missing git objects, do
not use `outputPreview` as state, and do not turn stack-management or read-only
commands into undoable operations.

Edits made outside sd after an operation do not block the undo. `sd undo` sets
that drift aside and `sd redo` restores it along with the operation's own state,
so the pair is a round trip rather than a discard. Until the redo runs, the drift
is held in the journal; recording a new operation invalidates the redo entry, and
the drift it was holding is retained separately rather than reclaimed with it.
`sd undo` still refuses any event that is not the top of the undo stack.

## Undo/redo coverage classification

`sd` undo and redo behavior is covered by the Rust native test suite. Commands
that cannot or should not participate in an undo/redo cycle are named explicitly
in Rust command and undo tests (for example network `pull`/`push`/`sync`,
bootstrap `init`/`connect`/`clone`, sidequest orchestration, merge-conflict
`resolve`/`continue`/`abort`, recovery tooling, configuration edits, and
artifact `pack`/`apply`) rather than being hidden behind a generic coverage-gap
label.

## Tags

| You know (git) | sd | Coverage |
| --- | --- | --- |
| `git tag <name>` | `sd label <name>` | ✅ Lightweight or annotated (`-t <msg>`) git tag. |
| `git tag -d <name>` | `sd label delete <name>` | ✅ |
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
etc.).

## The raw-git bypass list

These git workflows have no `sd` verb. Run them with plain `git`; the `sd`
workspace metadata is unaffected.

`git clone` · `git config` · `git remote` · `git merge` · `git rebase` ·
`git cherry-pick` · `git reset` · `git grep` · `git bisect` · `git reflog` ·
`git worktree` · `git sparse-checkout` · `git submodule` · `git lfs` ·
`git filter-repo` · `git gc` · `git difftool` · `git mergetool`

Configured editors, diff tools, merge tools, and other external Git tools are
also raw-Git bypasses. `sd` does not launch them. Use the corresponding plain
Git workflow when that configured integration is required.

Unpushed tip-tree collapse is not on this list: use `sd stream compact` (see the
matrix above). Path-preserving history filters stay raw `git filter-repo`.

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
  worktree from HEAD or an earlier revision. Pathspecs may be literal files,
  `./...` / `dir/...` (recursive), `dir/*` (direct children only), directories,
  or globs (`*`, `?`); `@<rev>` defaults to `HEAD`.

`sd rewind` accepts any git rev (sha, short sha, branch, tag, `HEAD~N`) and the
`YYYY/MM/DD` date form, and supports `-n` (preview) and `-f` (act with opened
files).

---

## Working-tree materialization

Whenever `sd` restores committed content to the working tree — revert, merge
path restore, `merge --abort`, resolution take-ref/take-bytes, reconcile clean
writes, and change apply — it materializes the file through git's own filters,
not by raw-writing blob bytes. Concretely, it resolves the blob with
`git cat-file --filters --path=<repo-rel> <sha>` (applying the smudge and EOL
filters) or, for in-memory content, hashes with `git hash-object -w --path=...`
and reads it back the same way. The result is byte-for-byte identical to what a
native `git checkout` of that blob would place on disk.

Why it matters: on repos with `core.autocrlf`, `.gitattributes` `text`/`eol`
rules, LFS, or custom clean/smudge filters, the committed blob (clean form) and
the checked-out file (smudge form) differ. Raw-writing the blob bytes would put
the file in clean form, so `git status` would report the path as modified even
though nothing changed. Filter-aware materialization removes that spurious
"drift".

Deliberately kept raw (never re-filtered): conflict markers, rollback/backup
snapshots, and worktree-form captures such as shelve content. These are not
committed blobs and must not be pushed back through the smudge filter, which
would double-convert and corrupt them.

Auditing for drift: compare **blob OIDs**, not raw file bytes. Hash the
working-tree file with the clean filter (`git hash-object --path=<rel> <file>`)
and compare it to the tree's blob OID (`git rev-parse HEAD:<rel>`). Equal OIDs
mean the content matches even when the raw on-disk bytes differ by EOL.

## Reading committed content for comparison

Materialization is the write half of one rule; this is the read half. Whenever
`sd` reads HEAD in order to compare it against the working tree, or to rebuild
content by combining it with working-tree bytes, it reads through the same
filters: `readHeadWorktreeForm` resolves the path's HEAD blob and returns it in
checkout form. Reading the raw blob instead pairs clean-form bytes with
smudge-form bytes, and on an `core.autocrlf`, LFS or custom-filter repo every
line then compares as changed.

This matters beyond cosmetics because chunk ownership records **line ranges**,
and a line range only means something relative to a chosen form. The ranges in
`pending.json` are expressed against checkout form, so any code that re-segments
a file, decides which chunks a changelist still owns, or rebuilds a changelist's
content must use checkout form to agree with them. Mixing the two forms here
does not merely misreport: it silently rebuilds the wrong content.

Which form a consumer needs is decided by the consumer, not by the reader:

- Chunk alignment, chunk rebuilds, and any comparison against the working tree
  use **checkout form**.
- Content that must round-trip through git as a stored object — pack facets,
  committed blobs, and anything handed to `writeWorktreeFiltered` as raw bytes —
  uses **blob form**. `blobForm` converts checkout-form content back.
- Published blob identifiers stay blob-form ids, so they still match
  `git rev-parse HEAD:<rel>` and `git hash-object --path=<rel>`.

`readHeadBlob` remains for consumers that genuinely want stored blob form.

## Staged-index diagnostics

`sd status` includes staged-path guidance in its `diagnostics` strings.
`sd doctor` reports each staged or conflicted path under `git-index-staged`.
The `issueKind` describes Git's status deltas: `staged` means an index change
without an index-to-worktree delta, `staged-and-worktree` means both deltas,
`staged-delete` means a staged deletion, `staged-typechange` means a file-type
change, and `conflicted` means unresolved index stages. These states do not
certify safe unstaging, byte equality, or consent to remove a staged snapshot.

`sd submit` still refuses selected staged non-delete files, with a hint to
run `sd doctor fix`. Submit preserves staging; doctor fix explicitly backs up
and unstages the reported paths. Moving a file between Soda changelists does
not clear Git staging.

## Phantom-dirty paths and fast-forward

`sd doctor` first checks for erased Git index stat metadata. It reports an
`index-stat-cache` issue without reading file contents and defers content checks
until repair. `sd doctor fix` verifies file contents once with libgit2 and refreshes
the cache under the index writer lock. It preserves indexed content and real edits,
refuses staged content, and shows terminal progress during verification. Whole
checkouts preserve valid stat metadata for unchanged files so later status checks
do not repeat this work.

A **phantom-dirty** path is one `git status` reports as worktree-modified while
its content is byte-identical to HEAD once git's clean filters and
`.gitattributes` are applied. It appears under `core.autocrlf=true` when the
committed blob is normalized to LF but the worktree holds a byte-different line
ending: `git status` flags the path, yet `git diff HEAD` is empty. `sd status`
already treats such a path as clean because soda compares against git's own HEAD
diff rather than the raw index stat.

Native `git merge --ff-only` does not. When the incoming commit also touches the
phantom path, git refuses the fast-forward with "would be overwritten by merge",
even though no real edit exists to lose. `sd pull` and `sd sync` handle this: on
a fast-forward that fails only because of phantom-dirty paths, soda restores
those paths from HEAD and retries the fast-forward once. The restore is
content-preserving because the two forms are equal after filters, and only paths
with an empty `git diff HEAD` are ever touched, so a genuine local edit is never
discarded and a real obstruction still fails loudly with git's own message.

`sd doctor` reports phantom-dirty paths as a `phantom-dirty` check, and
`sd doctor fix` refreshes their cached index stat data without rewriting file
bytes. It verifies that the refreshed blob and mode still match HEAD and the
index, then reopens the repository to confirm persisted clean status before
reporting a repair. This stat refresh keeps real edits and HEAD unchanged.
Failed validation or an index write error produces an issue instead of a
successful repair record. See the doctor record shape in
[`OUTPUT.md`](./OUTPUT.md).

`sd doctor fix` also unstages the staged paths reported by doctor. It saves an
exact original-index backup in the worktree's Git directory and reports its
`backupPath`. It restores those index entries to HEAD without changing worktree
files or Soda changelist assignments. Staged additions become untracked,
staged deletions become unstaged deletions, and conflicted stages are removed
without rewriting conflict markers. Without HEAD, it removes the staged entries.
Plain doctor and submit do not unstage anything. An existing Git index writer
lock prevents the repair; the command does not remove another writer's lock.

## Case-only path collisions

Git can track two paths that differ only in case, such as `README.md` and
`readme.md`, because a git tree is case-sensitive. A case-insensitive filesystem
cannot hold both files at once, so it materializes a single physical file and
the other tracked entry is left permanently git-dirty. Nothing an ordinary edit
or revert does can reconcile it, because the fix is to stop tracking one of the
two entries.

`sd status` and `sd doctor` surface this structurally. Status lists the group
under `caseCollisions` instead of falsely opening the dirty sibling for edit,
and `sd doctor` reports a read-only `case-collision` record naming the dirty
variant. Doctor never resolves it, even under `sd doctor fix`, because resolving rewrites
HEAD and only an explicit command may do that.

`sd revert <path> -f` resolves the collision. It commits the removal of the
colliding index entry, moves the branch or stream ref forward, and resyncs the
index to the new HEAD. The surviving variant already matches the single physical
file, so the worktree is never touched. Without `-f`, reverting a collision path
fails loudly and names the `-f` command instead of dropping the entry silently.
Bulk `sd revert -a` and `sd revert -c <cl>` never touch a collision, because
dropping a committed entry is not a bulk working-tree revert.
