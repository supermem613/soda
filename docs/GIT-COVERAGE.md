# Git coverage: what sd covers, and when to drop to git

`soda` is an agent-first overlay on git. The intent is that you live in `sd` for
the day-to-day version-control loop and reach for raw `git` only where this doc
says to. This is the inverse of [`ROADMAP.md`](../ROADMAP.md): the roadmap lists every
`sd` command and its status; this file starts from the git workflow you already
know and tells you the `sd` way, how complete it is, and where the seams are.

`sd` wraps git, so plain `git` always still works inside an `sd` workspace.
"Drop to git" below is a supported bypass, not a failure mode.

## Legend

- ✅ **sd verb** — a first-class `sd` command covers this git workflow. Use it.
- 🟡 **partial** — `sd` covers the common case; the noted gap falls back to git.
- 🔁 **raw git** — no `sd` verb by design or not yet; run plain `git`. This is an
  expected, supported bypass.
- ⛔ **out of scope** — delegated to the git host; see the roadmap's ⛔ sections.
- ✨ **soda-native** — a capability git has no concept for. No git command maps
  here; this is why `sd` exists.

Some rows are conceptual workflow mappings, not exact git-semantic equivalents.
Where the semantics differ (for example `sd shelve` leaves the workspace intact,
unlike `git stash`), the row is marked 🟡 and the gap is spelled out.

Output is JSON by default. Pass `--text` for the human form, `-ztag` for tagged.

---

## Get a repo

You start and configure a repo with git. `sd` takes over once you are inside a
working tree.

| You know (git) | sd | Coverage |
| --- | --- | --- |
| `git clone <url>` | `git clone <url>`, then run `sd` inside | 🔁 raw git. soda has no `clone`; clone with git, then the workspace is sd-ready. |
| `git init` | `git init` | 🔁 raw git. |
| `git config user.email …` | `git config …` | 🔁 raw git. `sd` reads your local git identity. |
| `git remote add …` | `git remote add …` | 🔁 raw git. |

## The daily edit loop (working tree to commit)

This is the loop `sd` is built for. The one conceptual shift: in git you `add`
files to a single index, then `commit`. In `sd` there is no mark-for-edit step —
your working-tree edits are **auto-discovered** into the `default` **changelist**
at the start of every command, and you **submit** that changelist. Group changes
into named changelists with `sd reopen` when you want more than one in flight.

| You know (git) | sd | Coverage |
| --- | --- | --- |
| `git status` | `sd status` | ✅ Branch, upstream divergence, and opened files grouped by changelist. |
| `git add <f>` (stage an edit) | (just edit the file) | ✅ Auto-discovered into the `default` changelist on the next `sd` command. No mark step. |
| `git add <new-file>` | (just create the file) | ✅ Auto-discovered as an add. |
| `git rm <f>` | (just delete the file) | ✅ Auto-discovered as a delete; `sd submit` lands the removal. |
| `git mv <a> <b>` | (rename on disk) | 🟡 Auto-discovered as a delete of `<a>` plus an add of `<b>`; no dedicated rename verb. |
| `git restore <f>` / `git checkout -- <f>` | `sd revert <f>` | ✅ Byte-exact restore to the have-revision (HEAD). |
| `git reset <f>` (unstage, keep edits) | `sd reopen -c <other-cl> <f>` | 🟡 `sd` has no unstaged tier; move the file to a different pending CL, or `sd revert` to drop the edit entirely. |
| `git diff` | `sd diff` | ✅ Opened-file diff, grouped by changelist. Each JSON record carries `path`, `action`, `cl`, `oldPath`, `newPath`, `format`, `additions`, `deletions`, and chunk-only `diff` text, so an agent reads the structured answer instead of parsing text. No `-du` / `-dn` / `-dc` format switches by design; the structured record replaces them. |
| `git diff --name-only` | `sd diff` (read the `path` fields) | ✅ The `path` of each record is the changed-file list; no separate flag. |
| `git diff --numstat` | `sd diff` (read `additions` / `deletions`) | ✅ Per-file added and deleted line counts are fields on each record. |
| `git commit -m "…"` | `sd submit -d "…"` | ✅ Commits the opened changelist with a compare-and-swap HEAD advance. |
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
| Put this step's files in their own changelist | `sd reopen -c step-1 <f>` |
| Split one file's changes across changelists | `sd chunk -c <cl> <file>:<a>-<b>` |
| Read which chunk belongs to which changelist | `sd chunks [<file>]` |
| List what is open, by changelist | `sd opened -a` (or `sd status`) |
| Move files between changelists | `sd reopen -c <cl> <files…>` |
| Drop just one changelist's edits | `sd revert -c <cl> -a` |
| Land just one changelist | `sd submit -c <cl> -d "…"` |
| Create / edit / delete a changelist shell | `sd change` |

git's single index cannot hold two independent in-progress stages at once; `sd`
changelists are exactly that. See [`AGENTIC.md`](./AGENTIC.md) for the
one-changelist-per-step workflow this enables.

## Branches and switching

| You know (git) | sd | Coverage |
| --- | --- | --- |
| `git branch` | `sd branch` | ✅ List, create, or delete branches. |
| `git switch <b>` / `git checkout <b>` | `sd switch <b>` | ✅ |
| `git switch -c <b>` | `sd switch -c <b>` | ✅ Creates the branch at HEAD first. |
| `git branch -d <b>` | `sd branch -d <b>` | ✅ |
| `git merge <b>` | `git merge <b>` | 🔁 raw git by design. Merging is git's job; soda's reconciler only unions inbound divergence on pull/sync. There is no `sd integrate` / `sd merge` surface and none is planned. |
| `git rebase` | `git rebase` | 🔁 raw git. |
| `git cherry-pick` | `git cherry-pick` | 🔁 raw git. |

## Sync with the remote

`sd` folds `git fetch` into its reconcile verbs and adds an append-only union
that git's working-tree merge cannot express without false conflicts.

| You know (git) | sd | Coverage |
| --- | --- | --- |
| `git fetch` | folded into `sd pull` / `sd sync` | 🟡 No fetch-only verb. The fetch is folded into the reconcile verbs: `sd pull` fetches then fast-forwards the workspace; `sd sync` fetches then publishes. For a pure fetch that touches nothing else, run `git fetch`. |
| `git pull` (catch up / reconcile) | `sd pull` | ✅ Union append-only and disjoint-path divergence, fast-forward the workspace, no push. Reports local commits ahead for `sd push` to land. |
| `git push` (publish) | `sd push` | ✅ Plain fast-forward publish. Fails loudly when the upstream advanced, telling you to `sd pull` or `sd sync` first. |
| `git pull && git push` (sync a shared branch) | `sd sync` | ✅ The super-set: pull then push in one step, with a contention-retried compare-and-swap. |

The union is the point. When several agents or machines append to the same file
on the same branch (the eidos `REPO_NOT_READY` race), git pull/push reports a
textual conflict and stalls. `sd pull` / `sd sync` union any file whose merge
base is a byte-prefix of both sides, so every appended line from both sides
survives, and abort loudly and change nothing on a true same-path conflict.

## Move the workspace to a past revision

git lets you check out a commit (detaching HEAD) or one path at an older
revision. `sd` carries these forms on `sd sync`, inherited from Source Depot's
`sd sync //depot/...#rev` muscle memory.

| You know (git) | sd | Coverage |
| --- | --- | --- |
| `git checkout <rev>` (detached) | `sd sync @<rev>` | ✅ Checks out the commit, detaching HEAD. `<rev>` is any sha, short sha, branch, tag, or `HEAD~N`. |
| `git checkout <rev> -- <path>` | `sd sync <path>@<rev>` | ✅ Restores a single path at `<rev>`; HEAD is not moved. |
| Time-based checkout | `sd sync @<YYYY/MM/DD>` | ✅ Checks out the commit at or before that date on the current branch. |
| `git switch <branch>` (reattach) | `sd switch <branch>` | ✅ |

See the design note at the end of this file: these revspec forms work today, but
overloading the network-mutating `sd sync` with local time-travel is a known
rough edge under review.

## History and inspection

| You know (git) | sd | Coverage |
| --- | --- | --- |
| `git log` | `sd changes` (alias `sd log`) | ✅ Submitted changelists are identified by commit sha. |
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
| `git revert <commit>` | `sd undo <cl>` | ✅ Inverse of a submitted changelist, opened as a new pending CL (no merge commit). |
| `git restore <f>` / `git checkout -- <f>` | `sd revert <f>` | ✅ |
| `git reset --hard` | `git reset --hard` | 🔁 raw git. Destructive ref/worktree rewrites are left to git on purpose. |
| `git stash` | `sd shelve` | 🟡 Snapshots a changelist's files into a shelf but leaves the workspace intact. For git-stash semantics (snapshot then clean the workspace) run `sd shelve -c <cl>` then `sd revert -c <cl> -a` (`sd shelve` then `sd revert -a` for the default changelist). |
| `git stash pop` | `sd unshelve -s <cl>` | 🟡 Restores the shelved files but keeps the shelf, so it matches `git stash apply`, not `pop`. To drop the shelf afterward run `sd shelve -c <cl> -d`. |
| `git clean -fdx` | `git clean -fdx` | 🔁 raw git. |
| Checkpoint / rewind a work step | `sd pack` / `sd apply` | ✨ soda-native. A `.dpk` snapshots a changelist outside the branch, so rewinding never rewrites git history. See [`AGENTIC.md`](./AGENTIC.md) and [`PACK-FORMAT.md`](./PACK-FORMAT.md). |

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
  history. Validated byte-for-byte against real SDPack archives.
- **Append-only divergence union** — `sd pull` / `sd sync` converge concurrent
  appends to the same file with zero loss, removing the merge friction that
  stalls shared append-only stores.

## Out of scope (delegated to the git host) ⛔

`sd` deliberately does not cover identity, access control, work-item tracking,
review, or server administration. These belong to the git host (GitHub, ADO,
etc.). The roadmap enumerates the specific Source Depot verbs (`user`, `group`,
`protect`, `login`, `job`, `review`, `lock`, `counter`, `triggers`, `verify`,
`obliterate`, `export`, client views, sidecar GC) under its ⛔ sections.

## The raw-git bypass list

These git workflows have no `sd` verb. Run them with plain `git`; the `sd`
workspace is unaffected. None of these are planned as `sd` surfaces except where
the roadmap marks them ❌ (planned) rather than a permanent bypass.

`git clone` · `git init` · `git config` · `git remote` · `git commit --amend` ·
`git add -p` · `git merge` · `git rebase` · `git cherry-pick` · `git reset` ·
`git clean` · `git blame` · `git grep` · `git bisect` · `git reflog` ·
`git worktree` · `git sparse-checkout` · `git submodule` · `git lfs` ·
`git filter-repo` · `git gc`

The rule of thumb: if it rewrites history, manages identity, or is a niche
inspection tool, it stays in git. Everything in the daily author loop is `sd`.

---

## Design note: the `sd sync` revspec fate

`sd sync` now means two unrelated things:

1. **Reconcile and publish** (bare `sd sync`) — a network, mutating, daily-loop
   operation.
2. **Move the workspace to a revision** (`sd sync @<rev>`, `sd sync <path>@<rev>`,
   `sd sync @<date>`) — a local time-travel operation that detaches HEAD or
   rewinds one file.

These share a verb only because Source Depot spelled both `sd sync`. For a git
user the overload is surprising: `sd sync @2025/01/01` reads like "sync as of a
date" but actually detaches HEAD onto an old commit. The reconcile and the
time-travel forms have nothing in common operationally.

**Options for review:**

- **A. Status quo.** Keep both on `sd sync`. Zero churn, preserves SD muscle
  memory, accepts the conceptual overload.
- **B. Split the verb (recommended).** Keep bare `sd sync` as reconcile-and-
  publish only. Route the revspec forms to verbs that match their git concept:
  `git checkout <rev>` → a detaching `sd switch --detach <rev>`; the single-path
  form → `sd print <path>@<rev>` (once `print` learns revspecs) or
  `sd revert <path>@<rev>`. Leave `sd sync <rev>` as a thin deprecated alias for
  one release so existing scripts keep working.
- **C. Document only.** Keep the code as-is but treat the revspec forms as an
  advanced, documented corner rather than a first-class daily verb.

The split in option B is the cleaner long-term shape because it makes each verb
mean exactly one thing and aligns `sd` with the git command a user already
knows. It is **not implemented**; this note exists to drive that decision. Until
it is made, the forms documented above are the supported behavior.
