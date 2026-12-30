# Inspecting history — never fall back to git

Read-only archaeology on **any** commit (yours or another author's, by short or
full SHA) runs entirely through `sd`. Reach for raw `git log`/`git show`/`git
diff <sha>` never. Output is JSON-only; parse `data`.

## The log

```text
sd history          # streams with { sha, subject } per commit + submitted tail
sd history -m 1     # latest submitted change (never --limit or -n)
sd history -m 20    # cap the submitted tail
sd history -u       # outgoing commits against the live push destination
sd history -u -t    # choose the range from the live destination branch state
sd history -u -B -t # same range, but never infer a destination
sd history -u -x    # absent branch only: omit commits already on other live branches
sd history -u -b <remote>/<branch>  # live inspection with a binding guard
sd history -u -r <rev|none> -b <remote>/<branch>
                    # base override and binding guard
sd history -u -l    # local-only outgoing resolution
sd history -u -T <file|-> [-0] [paths...] # literal/batched plus positional path filters
```

Without `-u`, `sd history` groups commits by stream and adds a submitted tail.
Use `-m <count>` to limit that tail. Use `sha`, `subject`, and
`submitted[].description` to select a commit to inspect.

With `-u`, the result is the full outgoing history object:
`{ head, base, remote, remoteBranch, pushEndpoint, pushEndpointId, fullHistory, commits[] }`.
Live history reads the push destination, even with `-b`. Save `data.pushEndpointId`
for [guarded publication](streams-and-sync.md#publishing-sd-push). `pushEndpoint`
is for display only. Both offline forms return a null ID. `-l` refuses a tracking
ref from a different fetch URL. `-r` also returns a null display endpoint.
For an absent branch, `-u` walks all local history. `-u -x` excludes commits
reachable from any advertised branch at the push destination. `base` stays
null. Do not combine `-x` with `-r` or `-l`.

Use `-u -t` instead of a preliminary `-u` followed by `-u -x`. Both `-t`
and `-B` add `destinationExists`. With `-t`, if true, inspect `base..head`. If false, `base`
is null and Soda excludes commits reachable from any advertised branch head.
Soda uses one snapshot of the push destination. It downloads missing commits
for all branches without updating tracking refs. Do not combine `-t` with
`-x`, `-l`, or `-r`. A failed read does not establish absence.

`-B` requires live `-u` and a stored or tracked binding. It permits `-t` or
`-x`, not `-l` or `-r`. `detail.code: unbound` means no binding, not a
transport failure. `headState: unborn` means there is no local commit.
Use `sd files -s -p -B -H -T <file>` for both comparisons and history.

Each commit carries
`commit`, `parents`, `subject`, and per-file rows
`{ path, oldPath?, status, blobOid, sha256, crlfSha256? }`. For a rename, either
`oldPath` or `path` matches the filter. Hashes describe `path`. The scan includes merge commits;
`-r <rev|none>` selects the base (`none` walks to root), `-l` disables live fetch,
`-b` guards the resolved binding, `-T/-0` read literal path filters, and `-m` caps
the result after outgoing path filtering.

## Status and revision resolution (rev-parse)

```text
sd status                     # full snapshot: head, branch, remote, remoteBranch, upstream, repoRoot, CLs, sidequests
sd status -s                  # fast summary only (skips per-file arrays and sidequest registry read)
sd describe <ref>             # data[].commit = full sha for ANY ref (HEAD~1, branch, tag, short sha)
```

Replaces `git rev-parse`. `sd status` carries the current head sha
(`data.summary.head`), branch (`data.summary.branch`), and repo root
(`data.summary.repoRoot`). To resolve any symbolic revision into its full commit
sha, read `data[].commit` from `sd describe <ref>`.

## Tracked files and file bytes (`sd files`, `sd print`, `sd materialize`)

```text
sd files <pattern...>                   # list tracked files: dir/... (recursive), dir/* (direct children), ., *, ?
sd files -s <paths...>                  # batch status for repo-relative paths
sd files -s -T <file|-> [-0]             # literal path list; -0 for NUL separators
sd files -s -r <rev|none> <paths...>     # compare against explicit revision/absent remote
sd files -s -u [-b <remote>/<branch>] <paths...> # compare with live upstream
sd files -s -p [-b <remote>/<branch>] <paths...> # or -f <file|->; returns owners, guards, and divergence
sd print "<path>@<sha>"                 # file bytes at a past commit (e.g. sd print "src/foo.ts@550e17c", "src/*@HEAD~1")
sd print "<path>@HEAD~1"                # relative revs, branches, and tags work too
sd materialize <path>                   # inspect base/post bytes for an opened file (or -c <cl>)
sd materialize <path> -s <sequence>     # inspect base/post bytes for a specific DPK/history record
```

Quote `"<path>@<rev>"` so the shell does not treat `@` specially. `sd files`,
`sd print`, and `sd filelog` resolve tracked-file selectors relative to `cwd`
(`dir/...` recursive, `dir/*` direct children only, `.` under `cwd`, `*`, `?`);
`sd materialize` requires one concrete repository file path.

`files -s` returns one deduplicated status row per repo-relative path:
`{ path, tracked, ignored, opened, changelist, remoteExists, matchesRemoteTip }`.
Check `remoteExists` to distinguish a remote file from a deletion. A missing
local file never matches remote content. Both fields are null without
`-r`/`-u`/`-p` and false for `-r none`; `-u` uses
a live upstream fetch and `-b` requires the binding to match.
`-u` stays fetch-oriented. `-p` is a separate live push-endpoint comparison and
returns `{ files, head, remote, remoteBranch, remoteTip, ahead, behind, pushEndpoint, pushEndpointId }`
instead of the array. Each row in `files` adds `owners`, the pending changelist
memberships for that path. Use `owners` instead of the single `changelist`
to detect shared files. An unopened file has no owners. An implicit edit has
`["default"]`. This read does not update tracking refs. For an absent branch,
`remoteTip` is null, `ahead` counts all local commits, and `behind` is zero.

## One commit: message, files, stat, and diff

There is no single `git show <sha>` equivalent; compose two read commands.

```text
sd describe <sha>   # commit message / body. Accepts a short (7-char) or full SHA
                    # from ANY author, not just your own changelists.
sd diff -c <sha> -v stat   # compact stat-only counts; no patch or full-body bloat
sd diff -c <sha> -v patch  # unified hunks; no full file images
sd diff -c <sha> -v full   # full-content view (default)
```

- `sd describe <sha>` → the `git show <sha>` message header/body.
- `sd diff -c <sha> -v stat` → compact `git show <sha> --stat`-style file list
  and counts without patch or full-body bloat.
- `sd diff -c <sha> -v patch` → unified hunks without full file images.
- `sd diff -c <sha> -v full` → the complete view; `full` is the default.

Known gap: `sd describe` does not itself emit a file list or diffstat, so the
stat view requires the second `sd diff -c <sha> -v stat` call. That is the intended path,
not a workaround.

## A single file's revision history (`sd filelog`)

```text
sd filelog "<path>"             # { path, revisions: [ { cl, date, description } ] }
sd filelog "<path>" -m 10       # cap revision count
sd filelog -s "<text>" "<path>" # revisions where the literal occurrence count changes
sd filelog -l 20,35 "<path>"    # evolving line-range metadata and focused patches
```

Replaces `git log -- <path>` / `git log --follow <path>` for the per-file view.
`-s` is case-sensitive Git pickaxe behavior and preserves normal rename
following. `-l` accepts one literal tracked `HEAD` path and a one-based
inclusive range, returning `data.file` with resolved `startCl`, requested range,
and Git-ordered revisions carrying parent SHAs and a focused `diff` (native Git
line-history traversal without rename following).

## Per-line attribution (`sd annotate`)

```text
sd annotate "<path>"            # one record per line: { line, sha, author, email, date, summary }
sd annotate "<path>@HEAD~1"     # attribute lines as of an older revision
```

Replaces `git blame`. Each line is a structured record carrying full `sha`,
`author`, `email`, ISO `date`, and commit `summary`. Quote `"<path>@<rev>"` so
the shell does not treat `@` specially.

## Diffing: worktree, CL, commit, range, and pack (`sd diff`)

```text
sd diff                          # pending worktree diff across opened files
sd diff -v stat                  # compact per-file stat counts
sd diff -v patch                 # unified hunks without full file images
sd diff -v full                  # full-content view (default)
sd diff -- <path...>             # pending worktree diff scoped to opened paths
sd diff -c <cl-or-sha>           # diff one pending CL or one committed change (SHA/ref)
sd diff -r <a> -t <b> [paths...] # committed range diff (<a>..<b>); -t defaults to HEAD
sd diff -p <file.dpk>            # inspect the diff inside a .dpk pack file
sd diff -s <name>                # active local sidequest, including working changes
```

`-v <stat|patch|full>` selects the diff projection; omit it or use `full` for
the complete view. It applies to worktree diffs, pending path diffs,
`-c <cl|sha>` diffs, `-r/-t` committed ranges, and `-p <file.dpk>` diffs.
`-v stat` gives compact stat-only counts. `-v patch` gives unified hunks without
full file images. `sd diff -c <sha> -v stat` gives compact stat-only counts
without patch or full-body bloat. `-r` (from revision) is read-only and cannot
combine with `-c`, `-s`, or `-p`.

## Interactive viewers for humans (`sd tdiff`, `sd vdiff`)

Agents must **not** launch interactive viewers; use `sd diff` for JSON output.
Suggest these only when a human wants a visual review:

```text
sd tdiff [-c <cl|sha>] [-m <sha>] [-s <stream>] [-p <file.dpk>] [-i <rev>] [paths...]
sd vdiff [-c <cl|sha>] [-m <sha>] [-s <stream>] [-p <file.dpk>] [-i <rev>] [-w] [paths...]
```

- `-c <cl|sha>`: view one pending CL or commit; `-m <sha>`: view a merge commit
- `-s <name>`: review a local sidequest from the origin (`-s .` inside the
  child). Both viewers default to Working. Select **Sidequest: <name>** in
  **Sidequests**, between **Working Changes** and **History**. This read-only
  view shows the net change from the common base through committed changes,
  pending changelists, and nonignored untracked files. It does not switch worktrees.
- `-s <stream>` still selects ordinary streams. `-p <file.dpk>` selects a DPK archive.
- `-r <rev>`: view diff from revision; `-w` (`vdiff` only): stay open and watch

## git → sd inspection map

| git (do not use) | sd |
| --- | --- |
| `git log` / `git log --oneline` | `sd history [-m <n>]` |
| `git ls-files <pattern>` | `sd files <pattern...>` |
| `git show <sha>` (message) | `sd describe <sha>` |
| `git show <sha> --stat` / full patch | `sd diff -c <sha> -v stat` / `sd diff -c <sha> -v patch` (`sd diff -c <sha>` for full) |
| `git show <sha>:<path>` | `sd print "<path>@<sha>"` |
| `git log -- <path>` | `sd filelog "<path>" [-m <n>]` |
| `git log -S <text> -- <path>` | `sd filelog -s "<text>" "<path>"` |
| `git log -L <start>,<end>:<path>` | `sd filelog -l <start>,<end> "<path>"` |
| `git blame <path>` / `git blame <rev> -- <path>` | `sd annotate "<path>"` / `sd annotate "<path>@<rev>"` |
| `git diff` / `git diff -- <path>` | `sd diff` / `sd diff -- <path>` |
| `git diff <a> <b>` / `git diff <a>..<b>` | `sd diff -r <a> -t <b>` |
| `git rev-parse HEAD` | `sd status` → `data.summary.head` |
| `git rev-parse --abbrev-ref HEAD` | `sd status` → `data.summary.branch` |
| `git rev-parse --show-toplevel` | `sd status` → `data.summary.repoRoot` |
| `git rev-parse <ref>` (ref → full sha) | `sd describe <ref>` → `data[].commit` |

When unsure of a flag, `sd help <command>` and `sd schema` are authoritative —
trust them over any cheat sheet.
