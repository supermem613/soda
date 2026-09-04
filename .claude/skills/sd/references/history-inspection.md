# Inspecting history — never fall back to git

Read-only archaeology on **any** commit (yours or another author's, by short or
full SHA) runs entirely through `sd`. Reach for raw `git log`/`git show`/`git
diff <sha>` never. Output is JSON-only; parse `data`.

## The log

```text
sd history          # streams with { sha, subject } per commit + submitted tail
sd history -m 20    # cap the submitted tail
```

Replaces `git log` / `git log --oneline`. `sd history` groups by stream and adds
a bounded submitted tail rather than a single flat list, but it carries the same
`sha` + subject you need to pick a commit to inspect.

## Resolve a revision, branch, or repo root (rev-parse)

```text
sd status                     # data.summary.head    = git rev-parse HEAD (full sha)
                              # data.summary.branch  = git rev-parse --abbrev-ref HEAD
                              # data.summary.repoRoot = git rev-parse --show-toplevel
sd describe <ref>             # data[].commit = full sha for ANY ref (HEAD~1, branch, tag, short sha)
```

Replaces `git rev-parse`. `sd status` carries the current head sha, branch name,
and repo root as summary fields, so there is no separate resolve verb. To turn a
symbolic revision into its full commit sha, read `data[].commit` from
`sd describe <ref>`; it resolves branches, tags, `HEAD~n`, and short shas.

## One commit: message, files, stat, and diff

There is no single `git show <sha>` equivalent; compose two read commands.

```text
sd describe <sha>   # commit message / body. Accepts a short (7-char) or full SHA
                    # from ANY author, not just your own changelists.
sd diff -c <sha>    # per-file entries for that committed change:
                    #   { path, action, additions, deletions, diff }
                    # additions/deletions ARE the --stat; diff is the full patch.
```

- `sd describe <sha>` → the `git show <sha>` message header/body.
- `sd diff -c <sha>` → the `git show <sha> --stat` file list + counts, plus the
  full unified diff in the same call.

Known gap: `sd describe` does not itself emit a file list or diffstat, so the
`--stat` view requires the second `sd diff -c` call. That is the intended path,
not a workaround.

## A file's contents at a past commit

```text
sd print "<path>@<sha>"        # e.g. sd print "src/foo.ts@550e17c"
sd print "<path>@HEAD~1"       # relative revs work too
```

Replaces `git show <rev>:<path>`. The `@<rev>` suffix accepts a SHA (short or
full), `HEAD~N`, or any rev soda resolves. Quote the argument so the shell does
not treat `@` specially.

## A single file's revision history

```text
sd filelog "<path>"            # { path, revisions: [ { cl, date, description } ] }
sd filelog "<path>" -m 10
sd filelog -s "<text>" "<path>" # revisions where the literal occurrence count changes
sd filelog -l 20,35 "<path>"    # evolving line-range metadata and focused patches
```

Replaces `git log -- <path>` / `git log --follow <path>` for the per-file view.
`-s` is case-sensitive Git pickaxe behavior and preserves normal filelog rename
following. `-l` accepts one literal tracked HEAD path and a one-based inclusive
range. It returns `data.file` with the resolved `startCl`, requested range, and
Git-ordered revisions carrying parent SHAs and an opaque focused `diff`.
Line-history rename and merge traversal remains native Git behavior; Soda does
not combine `-l` with `--follow`.

## Per-line attribution (blame)

```text
sd annotate "<path>"           # one record per line: { line, sha, author, email, date, summary }
sd annotate "<path>@HEAD~1"    # attribute lines as of an older revision
```

Replaces `git blame`. Each line becomes a structured record carrying the full
`sha` of the commit that last changed it, the `author`/`email`, an ISO `date`,
and the commit `summary`, so an agent reads attribution as JSON instead of
parsing porcelain. The `@<rev>` suffix blames the file as of that revision
(SHA, `HEAD~n`, branch, or tag). Quote the argument so the shell does not treat
`@` specially.

## The delta between two revisions

```text
sd diff -i <a> -t <b>          # per-file records for the committed range
sd diff -i <a> -t HEAD src/... # narrow the range to a pathspec
sd diff -i <a>                   # -t defaults to HEAD
```

Replaces `git diff <a> <b>` and `git diff <a>..<b>`. Each record is the same
`{ path, action, additions, deletions, diff }` shape `sd diff -c` returns, so an
agent reads the structured delta instead of parsing patch text. Both revisions
resolve through soda's rev parser (branch, tag, `HEAD~n`, SHA). `--from` is
read-only and cannot combine with `-c`, `--stream`, or a DPK source. The
current-vs-worktree comparison stays on `sd diff -- <path>`.

## git → sd inspection map

| git (do not use) | sd |
| --- | --- |
| `git log` / `git log --oneline` | `sd history` |
| `git show <sha>` (message) | `sd describe <sha>` |
| `git show <sha> --stat` | `sd diff -c <sha>` (per-file additions/deletions) |
| `git show <sha>` (full patch) | `sd diff -c <sha>` (includes unified diff) |
| `git show <sha>:<path>` | `sd print "<path>@<sha>"` |
| `git log -- <path>` | `sd filelog "<path>"` |
| `git log -S <text> -- <path>` | `sd filelog -s "<text>" "<path>"` |
| `git log -L <start>,<end>:<path>` | `sd filelog -l <start>,<end> "<path>"` |
| `git blame <path>` / `git blame <rev> -- <path>` | `sd annotate "<path>"` / `sd annotate "<path>@<rev>"` |
| `git diff <a> <b>` / `git diff <a>..<b>` | `sd diff -i <a> -t <b>` |
| `git rev-parse HEAD` | `sd status` → `data.summary.head` |
| `git rev-parse --abbrev-ref HEAD` | `sd status` → `data.summary.branch` |
| `git rev-parse --show-toplevel` | `sd status` → `data.summary.repoRoot` |
| `git rev-parse <ref>` (ref → full sha) | `sd describe <ref>` → `data[].commit` |

When unsure of a flag, `sd help <command>` and `sd schema` are authoritative —
trust them over any cheat sheet.
