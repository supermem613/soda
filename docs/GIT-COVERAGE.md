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

## Command coverage matrix (generated)

This table is generated from the `gitEquivalence` manifest in
[`rust/src/command_contract_catalog.json`](../rust/src/command_contract_catalog.json) by
[`scripts/generate-git-coverage.mjs`](../scripts/generate-git-coverage.mjs). It
is the machine-checked index of the git->sd mapping; the prose sections below
add workflow detail. Do not edit the region between the markers by hand — run
the generator instead.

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
| `git diff <a> <b>` | Diff the committed delta between two revisions. | `sd diff -i <a> -t <b>` | ✅ full |
| `git diff <a>..<b>` | Diff the committed delta across a revision range. | `sd diff -i <a> -t <b>` | ✅ full |
| `git fetch` | Update remote-tracking refs without changing HEAD or the working tree. | `sd pull -e` | ✅ full |
| `git log` | Read commit history for the current stream. | `sd history` | ✅ full |
| `git log -L <start>,<end>:<path>` | Trace how an evolving line range changed across revisions. | `sd filelog -l <start>,<end> <path>` | ✅ full |
| `git log -S <text> -- <path>` | Find file revisions where a literal text occurrence count changes. | `sd filelog -s <text> <path>` | ✅ full |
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

During recovery, `sd unsubmit` compares each raw old-tip blob with the Git-clean
form of the actual worktree bytes. This accepts Git-clean-equivalent worktree
images, such as CRLF bytes that clean to the old LF blob, without rewriting the
local bytes. This comparison does not change explicit chunk-owner assignments.

Absolute and relative pending paths share the same repository-relative
identity. Reverting the returned changelist therefore restores its files
without creating duplicate entries owned by `default`, while preserving
unrelated real edits.

### Unsubmit preview and mutation boundary

`sd unsubmit -a -n` is a read-only check. The JSON may include
`previewBlockers`, which reports a condition that would prevent the real
history rewrite. Preview success means only that the candidate was calculated;
it does not mean actual unsubmit can proceed. Index-only staged data is
preserved during preview. Actual mutating commands back up and unstage
the index, but active recovery validates its original index state before
cleanup. Unstaging does not remove real worktree edits or resolve transaction
conflicts.

---

## Get a repo

You can start a repo with `sd clone` or `sd init` directly. Existing raw-Git
working trees can still be adopted with `sd init` when you want soda's managed
workspace.

| You know (git) | sd | Coverage |
| --- | --- | --- |
| `git clone <url>` | `sd clone <url>` | ✅ `sd clone` uses the remote's humanish repository name when you omit a target directory, then adopts the fresh clone as its final step so the new checkout is immediately soda-ready. |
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
| `git pull` (catch up / reconcile) | `sd pull` | ✅ Union append-only and disjoint-path divergence, fast-forward the workspace, no push. Reports local commits ahead for `sd push` to land. |
| `git push` (publish) | `sd push` | ✅ Fast-forward publish for an unrewritten stream, or protected `--force-with-lease` publish after a published named stream is rewritten. Fails loudly when the upstream advanced. Raw `git push` is blocked by the managed interlock in sd-powered repos. |
| `git pull && git push` (sync a shared branch) | `sd sync` | ✅ Reconciles and publishes the attached default stream in one step, with a contention-retried compare-and-swap. |

Native force-with-lease publication checks the fetched remote OID again during
push negotiation, before sending the update. A competing update between fetch
and push is retained. Native push also checks each receive-pack reference status:
a server rejection is an error, not a successful publication. Stream publication
metadata is updated only after the server accepts the push.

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

`history` shows the current stream first and defaults to 25 submitted changes
from HEAD. `-m` changes that tail limit, including zero. Submitted dates retain
the author offset. The default stack uses the recorded default branch and its
cached Soda binding before Git upstream. Named stacks use their authoritative
stream refs, explicit base, cached binding or last-pushed tip before the default
merge base. Bound named streams retain their remote and PR fields. These
queries do not fetch or change stream state.

`filelog` defaults to 25 matching revisions per file. Use `-m` to change the
limit. Ordinary queries accept multiple paths and tracked-file patterns, follow
renames, and preserve author-date offsets. `-s` selects changes in the count of
literal, case-sensitive occurrences. `-l` requires one literal HEAD file and a
positive, one-based inclusive `start,end` range. Native range tracing follows
the selected lines backwards through edits and renames. Its patches retain the
whole selected range, including context and missing-final-newline markers.
Line-history merges retain their actual parents and can have an empty patch.
`-s` and `-l` cannot be combined.

## Undo, rewind, and stash

| You know (git) | sd | Coverage |
| --- | --- | --- |
| `git revert <commit>` | `sd revert <change>` | ✅ Reverses a submitted change into a new pending CL (no merge commit). |
| `git restore <f>` / `git checkout -- <f>` | `sd rewind <pathspec>` | ✅ |
| `git reset --hard` | `git reset --hard` | 🔁 raw git. Destructive ref/worktree rewrites are left to git on purpose. |
| unpushed history collapse (tip tree kept) | `sd stream compact` | ✨ soda-native. Collapses `base..HEAD` onto one commit with the current tip tree, writes a recovery ref, and reports oversized blobs in the ahead range. Opt-in with required `-d`; not a path-preserving filter-repo. |
| `git stash` | `sd shelf save [cl]` | ✅ One-way transform: archives the changelist's files into a shelf, then restores the working tree to have-rev and drains the pending CL, so the workspace is left clean like `git stash`. Prints an immutable shelf id (`s-…`) to address the shelf later. Omitted `cl` uses the non-empty default changelist, else the sole non-empty pending changelist; multiple non-empty CLs refuse with candidates. |
| `git stash pop` | `sd shelf restore [id] [-c <target>] [-n] [-d <text>] [-f]` | ✅ Restores the shelf by id and pops it (the shelf is consumed once the content is safely reopened), matching `git stash pop`. Omitted `id` uses the sole shelf when exactly one exists; zero or multiple shelves refuse with candidates. Shelved WIP is 3-way merged onto current HEAD (base=orig at save) so a moved base does not resurrect removed lines; conflicts land as durable carry conflicts. Pass `--keep` to apply without consuming, matching `git stash apply`. `-n`/`-d` preview the merge plan; `-f` takes shelved WIP whole-file instead of merging. |
| `git clean -fdx` | `sd clean -x` | ✅ Removes untracked and ignored files; a recovery `.dpk` is written first and `sd clean -n` previews. Plain `sd clean` skips ignored files. |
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
  worktree from HEAD or an earlier revision. Pathspecs may be files, `./...`,
  directories, or globs; `@<rev>` defaults to `HEAD`.

`sd rewind` accepts any git rev (sha, short sha, branch, tag, `HEAD~N`) and the
`YYYY/MM/DD` date form, and supports `-n` (preview) and `-f` (act with opened
files).

---

## Working-tree materialization

Whenever `sd` restores committed content to the working tree — revert, merge
path restore, `merge --abort`, resolution take-ref/take-bytes, reconcile clean
writes, and change apply — it uses the native checkout-form reader rather than
raw-writing blob bytes. Production does not invoke `git cat-file` or
`git hash-object`. The in-process engine and conversion code apply the selected
builtin EOL/encoding rules and configured smudge driver. Public readers and SDK
checkout have separate, tested conversion contracts; they are not one universal
Git or frozen-TypeScript byte oracle.

Why it matters: on repos with `core.autocrlf`, `.gitattributes` `text`/`eol`
rules, LFS, or custom clean/smudge filters, the committed blob (clean form) and
the checked-out file (smudge form) differ. Raw-writing the blob bytes would put
the file in clean form, so `git status` would report the path as modified even
though nothing changed. Filter-aware materialization removes that spurious
"drift".

The native checkout-form APIs and `sd status` support `.gitattributes`
`working-tree-encoding=UTF-16LE`, `UTF-16BE`, and BOM-bearing `UTF-16`. Encoding
conversion is strict, and status treats an encoded tracked file as clean only
when its cleaned form matches the index entry.

The native clean/blob/HEAD conversion APIs also execute configured one-shot
clean/smudge and process-v2 filters through the owned process boundary.
Process filters take precedence over one-shot commands. Required failures
return the driver name, operation and captured diagnostic. Optional failures
report the diagnostic on stderr and preserve the input at the filter stage.
Each conversion owns one process; it does not retain a batch process.
Native status compares configured clean-filter output with the index, so an
unchanged smudged file is clean. In file mode, `sd revert` discovers local edits
before selecting file targets and restores files through the checkout-form
reader. A plain file operand is not treated as a same-named tag. Submitted-change
handling retains its admission guards without first changing pending discovery
state. Explicit native `-f` submitted-change handling remains supported.
The seven SDK adapters cover path checkout, checkout at a revision, branch and
detached checkout, hard reset, fast-forward merge, and HEAD restore. They use
target-index attributes for checkout and preserve the native selection and
rollback contracts. Stage cleaning contracts ident after configured clean
filters and explicit encoding decode. Combined ident/CRLF/filter checkout and
stage controls also cover UTF-16LE. Public builtin forms retain literal `$Id$`;
SDK checkout expands it. This accepted distinction also applies to public DPK
preimages. It is not permission to admit configured smudge output as a preimage.

Native SDK checkout selection must preserve selected-policy error order.
For example, an unsupported encoding on an earlier selected file must remain
the reported error when a later baseline subtree is unavailable. A native
checkout over all target leaves can fail while building its baseline diff,
before it sends any `UPDATED` notification. Cancelling the first notification
does not protect that error order. The SDK now uses one native batch with
`dry_run_with_notifications()` from the local git2 patch. Native DRY_RUN sends
action notifications before it stops all writers. If batch selection fails,
the SDK replays the existing ordered per-leaf selection and policy checks.
An earlier selected-policy error wins. If replay finds no earlier error, the
batch error is returned before publication. Selection preserves canonical
worktree, HEAD, refs, index and ODB state.

`sd materialize` previews automatically discovered edits without saving pending
state. It retains worktree-form content and sizes but computes `postSha` through
the complete configured clean-filter pipeline.
Required clean-filter failures stop materialization without changing user,
pending, binding, or semantic metadata state.
`sd assign` uses canonical status to keep an unchanged filtered or encoded file
from being opened as an edit.

Worktree diff selection compares complete-clean bytes with the requested base
blob and retains mode-only changes. Inline original content uses HEAD checkout
form. Ordinary modified-text patch lines use canonical content, matching the
reference. A required clean-filter failure makes native `sd diff` return an
explicit error. This is an approved difference from the reference CLI, which
can report an empty successful diff after that failure.

Pending DPK packages preserve changed facets as raw worktree bytes for adds,
whole-file edits, and binary edits. Only text edits with chunk ownership
assignments combine the HEAD worktree form with selected edits and clean the
result to canonical blob form. Original facets remain canonical HEAD bytes.
DPK apply accepts an original facet that is canonical HEAD bytes or the exact
HEAD-tree, `INDEX_ONLY` builtin checkout form. It does not run a configured
driver to enlarge that accepted set. For an expected-text target whose raw
bytes classify as binary, an explicit working-tree encoding is decoded before
text classification. Malformed encoding and decoded binary content still fail.
Real apply
backs up and unstages the index, then discovers local edits and refuses opened targets, even with
`-f`. It converts and writes changed payloads in archive order, so filters can
read files applied by earlier records. A conversion or write failure restores
the original user-file bytes. Dry-run does not execute smudge filters.
Shelf restore retains raw changed facets and converts only canonical originals
through the complete checkout-form reader for comparison and merge. It refuses
local edits that differ from both HEAD and the shelf, even with `-f`, for edits
and deletes. One-shot, process-v2 and UTF-16LE/CRLF add/edit roundtrips are covered.
Ident submit, canonical CLI print and historical pack facets have controls in
both runtimes, with opposite-runtime apply for plain and UTF-16LE forms. Applied
bytes use each consumer's own public conversion contract, not SDK ident rules.

### Source-specific differences and remaining acceptance

Explicit direct-use controls pass for pending changes, a named stream and a
carried conflict written by either runtime and continued by the other. Native
startup verifies healthy owned managed hooks without requiring provenance
that the TypeScript no-prior installation never writes. Repair and prior-hook
restoration remain strict provenance operations. Native carried pull publishes
absolute owned pending paths while preserving revision identity, timestamps
and changelist ownership. Failed publication restores prior pending bytes.
Native layout retains the shared unsubmit lock sentinel before cross-runtime
reads, preserving existing sentinel and lease ownership. The controls check
unresolved pack refusal, resolved archive bytes, unaffected pending work,
protected refs/HEAD/index/worktree/profile/registry state and cleanup. They
neither normalize revision/time differences nor establish all G13 state families.
Accepted publication proof485 separately covers published
`refs/heads/<branch>` PR source refs, preserved ISO binding time, updated ISO
publication time and last-seen remote tip, explicit target ownership, valid
extension fields, and subsequent `history stack` consumption in both writer
directions. The former publication metadata gap is closed within that scope.

The live G13 restart tests use the sealed TypeScript 0.50.4 bundle and the
current native binary. They cover the original four basic handoffs, both
same-runtime controls, and journal/revert/undo/redo with continued writes.
The 12 successful interoperability/control cases retain exact native shelf
refusal and immediate continued-write checks. Four additional cases use real
revert records to check unknown history-level and operation-level JSON fields
through undo, redo and a subsequent mutation in both writer directions and
both same-runtime controls. Defined history fields still use native validation;
this does not establish extensions in every nested history schema.

Two separately named known-reference-defect controls cover frozen/frozen and
native/frozen shelf readers. Each proves successful shelf continuation before
the terminal local-edit refusal, exact refusal state protection, then exit 2
with `soda: internal error: soda: unsubmit-guard is locked by another sd operation.`
and unchanged protected state on the next guarded write. Frozen error handling
exits inside the guard and leaves its worker lease held. These are defect
controls, not successful post-refusal interoperability. Frozen-reader continued
mutation after refusal remains unproved. No lock is removed or bypassed, and
the sealed reference is unchanged. The captured Rust-only runtime-state replays
remain separate from this live proof.

The retained 12-case native Git/frozen comparison has four checkout differences.
`forced-nul-crlf` uses explicit text conversion in native Git: 7 bytes versus
6 in the frozen reader, which keeps the NUL-bearing input. For
`automatic-existing-crlf`, native Git preserves mixed existing CRLF: 12 bytes
versus 13 in the frozen reader. `full-1-73` and `full-11-73` each remain 9290
native bytes versus 9291 frozen bytes. Their control bytes follow an initial
printable region beyond the frozen reader's 8000-byte sample. All 12 clean-form
comparisons match. The comparison PASS does not mean all checkout outputs match.
The public native index reader's full-buffer/control-byte policy, SDK gix/Git
classification, and frozen sample-based policy remain separate source oracles.

Ordinary-index hard reset now selects target paths from the sparse patterns
before materialization and publishes skip-worktree flags for excluded target
entries. Git-CLI controls compare complete worktree contents and index identities
for cone and non-cone patterns, new and removed target paths, existing excluded
files and directories, and protected untracked data. Newly targeted excluded
paths retain existing untracked bytes instead of being overwritten. Additional
controls cover rule order, recursive globs, escaped pattern characters, BOM/CRLF,
case configuration, and empty or missing pattern files. The existing materializer
still applies conversion only to selected paths. These bounded controls do not
establish every sparse pattern, checkout adapter, or sparse-index format.
An actual sparse-directory index contains a `040000 docs/` entry and mandatory
`sdir` extension. Native libgit2 and Rust refuse it with
`unsupported mandatory extension: 'sdir'`; index, config, patterns, HEAD, branch,
selected and protected bytes, and the native sparse listing stay exact.
Public frozen/native sidequest controls cover both `src` and nested `src/cli`:
selected and ancestor bytes, complete index identities and skip flags, selected
`print` content, local-edit protection, origin state, registry ownership and
cleanup. Rust now accepts the documented nested directory instead of rejecting
it as a top-level-only path. Rust status normalization now treats an absent
stage-zero skip-worktree entry as unmaterialized, preserving staged changes
instead of reporting a worktree delete. Public `opened` and `status` controls
retain an actual selected-path delete and edit in both cone selections, with
unchanged index bytes. An SDK control also preserves a staged change to an
unmaterialized file and HEAD. The frozen writer's false-delete behavior remains
explicit in its own expectation. These bounded controls do not establish every
sparse pattern or sidequest operation, or repair pre-existing pending records.

Windows real-symlink checkout and stage fixtures report privilege
1314 on the current host; a capability skip is not real-link proof. Ubuntu WSL
is present, but direct `cargo --version` fails with `execvpe(cargo): No such file
or directory`. Unix executable, real-link and G8 runtime proof remains open;
no tool installation or Unix acceptance is implied.

Q3 measured 13,544 index entries and 256 selected paths: SDK 780.527683 seconds
versus native 0.592816 seconds. The full-target native-drain candidate was
rejected because it can hide an earlier selected policy error behind a later
native tree error. Preserve-current error priority remains the accepted choice.
The approved local git2 patch and ordered error replay remove per-leaf
selection from healthy input. The unchanged four-case whole-operation test
passed all bytes, HEAD, index, ODB and cleanup assertions on October 19, 2026:

| Source files / selected | Native seconds | SDK seconds | SDK/native |
| --- | ---: | ---: | ---: |
| 512 / 64 | 0.104091 | 0.774638 | 7.44 |
| 2,048 / 64 | 0.105366 | 1.359412 | 12.90 |
| 2,048 / 256 | 0.406713 | 4.337036 | 10.66 |
| 13,543 / 256 | 0.545835 | 14.938396 | 27.37 |

Each index also contains `.gitattributes`. The largest SDK case is 52.25 times
faster than the retained 780.527683-second RED measurement, but remains 27.37
times slower than native in this run. The test has no numeric timing assertion.
State PASS alone is not speed acceptance. In POR decision539, Marcus Markiewicz
(marcusm) explicitly accepted SDK 14.938396 seconds versus native 0.545835
seconds on 13,544 index entries / 256 selected paths as a documented local
performance limit and approved proceeding to remaining local verification.
This is not native parity, a numeric SLA, or a waiver of any other limitation.

A subsequent trial omitted per-entry literal pathspecs only for full-root
selection. Entry validation, empty-target handling, nonempty literal scope and
ordered error replay stayed unchanged. The unchanged whole-operation test
again passed all state assertions and eight fixture cleanups:

| Source files / selected | Native seconds | Trial SDK seconds | SDK/native | SDK seconds versus preceding run |
| --- | ---: | ---: | ---: | ---: |
| 512 / 64 | 0.098172 | 0.751140 | 7.65 | -0.023498 |
| 2,048 / 64 | 0.111692 | 1.259925 | 11.28 | -0.099487 |
| 2,048 / 256 | 0.415988 | 4.813819 | 11.57 | +0.476783 |
| 13,543 / 256 | 0.637828 | 16.458194 | 25.80 | +1.519798 |

This trial did not improve either 256-selected case. The largest SDK time rose
10.17 percent from 14.938396 seconds. A lower SDK/native ratio does not establish
a lower SDK time. The trial was removed and the preceding engine restored
exactly. The redundant-root-pathspec explanation did not produce the required
measured improvement. Do not repeat this correction without a changed
hypothesis. Decision539 accepts the preceding restored implementation's measured
local performance limit, not this rejected trial.

The current checker still reports **169 support / 7 DPK / 0 engine**, not a clean
semantic result. That count is scoped to `tests/support/dpk_sidequest.rs`,
`src/dpk_ops.rs`, and `src/git_engine.rs`, respectively, not all test support.
Accepted497 whole-`src` baseline checking passes with zero unbaselined findings
and zero stale entries against the unchanged 852-row baseline. It is not a
debt-free semantic gate. The exact three-file current check exits 1 with 176
`no-unchecked-failure` diagnostics. Current whole-`src` baseline checking also
passes without changing that baseline. The historical 331 whole-support-directory
measurement has a different scope and was not repeated. The integrated gate remains blocked on these campaign
residuals and the durable-state obligations in
[`REPLACEMENT-CONTRACT.md`](./REPLACEMENT-CONTRACT.md).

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
filters: `read_head_worktree_form` resolves the path's HEAD blob and returns it in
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
  committed blobs, and canonical inputs to `write_worktree_filtered` —
  uses **blob form**. `clean_worktree_form` converts checkout-form content back.
- Published blob identifiers stay blob-form ids, so they still match
  `git rev-parse HEAD:<rel>` and `git hash-object --path=<rel>`.

`read_head_blob` remains for consumers that need stored blob form. Rust semantic
checks and focused consumer tests guard this distinction. The retained
TypeScript mixed-form test is historical reference evidence, not a production
runtime check or proof that all current semantic findings are clean.

## Staged-index diagnostics

Read-only commands leave the index unchanged and warn about staging on stderr,
not in the JSON envelope. `sd status` retains its existing `diagnostics` strings.
`sd doctor` reports each staged or conflicted path under `git-index-staged`.
The `issueKind` describes Git's status deltas: `staged` means an index change
without an index-to-worktree delta, `staged-and-worktree` means both deltas,
`staged-delete` means a staged deletion, `staged-typechange` means a file-type
change, and `conflicted` means unresolved index stages.

Soda does not use Git staging. Mutating commands back up the original index
and unstage all staged paths without changing worktree bytes during cleanup.
Conflict inputs are read and recovery state is validated before clearing the
index. No mutating command is exempt. This includes submit and changelist assignment. The backup path
is reported on stderr. Preview commands only warn. `sd doctor fix` uses the
same backed-up repair and retains its structured repair records.

## Phantom-dirty paths and fast-forward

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

`sd doctor` uses raw libgit2 status to find stale index stat data even when
ordinary Soda status correctly treats the filtered content as clean.
It reports these paths as a `phantom-dirty` check, and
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
Plain doctor does not unstage anything. Doctor reports the current
worktree's `index.lock`. `sd doctor fix` removes a regular index lock whose
last-write age meets `doctor.indexLockStaleHours` (default: 24 hours), then
continues index repair. Set it with `sd config set doctor.indexLockStaleHours 48`;
add `-p` for a profile default. The workspace value takes precedence. Fresh
locks, future timestamps, and nonregular entries remain untouched. Metadata
and removal failures remain explicit issues. This is an age-based recovery
policy, not proof that the lock owner has stopped. An old paused writer can
still resume, so this policy accepts concurrent-writer risk.
Both doctor index repairs hold Git's writer lock from the initial snapshot
through publication. They serialize index changes in a private temporary
directory, so libgit2 does not replace Git's lock while writing. Handled failures
remove only this transaction's lock and temporary files and report cleanup
errors. Plain doctor never removes locks.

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
